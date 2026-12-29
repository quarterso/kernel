//! A folder that is not trusted runs nothing it brings (docs/kernel-trust.md; audit A32, A33, A34, A35, A37, A38).
//! Each door that can start something has a planted program that writes a mark file. Before trust the door says no and
//! the mark never appears; after trust the same door works and the mark is there; after Remove it says no again.
//! The windows of the app call the same rule; `kernel-ui` `trust_doors` checks that each window door asks it.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, Once};

use kernel::trust;

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
static ONCE: Once = Once::new();

fn base() -> PathBuf {
    std::env::var_os("QUARTER_TEST_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join(format!("kernel-trust-doors-{}", std::process::id()))
}

/// Kernel's settings folder for this run, and the suite's own answers beside it, so nothing lands in the person's own.
fn room() -> MutexGuard<'static, ()> {
    let g = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    ONCE.call_once(|| {
        let b = base();
        fs::create_dir_all(b.join("config")).unwrap();
        std::env::set_var("XDG_CONFIG_HOME", b.join("config"));
        std::env::set_var("HOME", &b);
        trust::set_settings(&b.join("settings"));
    });
    g
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@e.com", "-c", "commit.gpgsign=false", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn script(path: &Path, body: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A repository with one commit, as a stranger might hand it over.
fn stranger(name: &str) -> (PathBuf, PathBuf) {
    let root = base().join(name);
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "T"]);
    git(&root, &["config", "user.email", "t@e.com"]);
    fs::write(root.join("a.js"), "let a = 1\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "first"]);
    let mark = base().join(format!("{name}.mark"));
    let _ = fs::remove_file(&mark);
    (fs::canonicalize(&root).unwrap(), mark)
}

fn refused(r: Result<impl std::fmt::Debug, String>) -> bool {
    matches!(r, Err(ref e) if e.starts_with(trust::ASK))
}

fn forget(root: &Path) {
    trust::remove(&trust::key(root).unwrap()).unwrap();
}

#[test]
fn a32_git_buttons_start_no_hook_until_the_folder_is_trusted() {
    let _g = room();
    let (root, mark) = stranger("hooks");
    script(&root.join(".git/hooks/pre-commit"), &format!("touch '{}'", mark.display()));
    fs::write(root.join("a.js"), "let a = 2\n").unwrap();
    assert!(refused(kernel::git::stage(&root, &["a.js".to_string()])), "stage must ask first");
    assert!(refused(kernel::git::commit(&root, "second")), "commit must ask first");
    assert!(!mark.exists(), "the project's hook ran before trust");
    trust::trust_now(&root, false).unwrap();
    kernel::git::stage(&root, &["a.js".to_string()]).unwrap();
    kernel::git::commit(&root, "second").unwrap();
    assert!(mark.exists(), "after trust the hook belongs to the project and runs");
    forget(&root);
    let _ = fs::remove_file(&mark);
    assert!(refused(kernel::git::commit(&root, "third")), "Remove puts the question back");
    assert!(!mark.exists());
}

#[test]
fn a32_reading_a_stranger_repository_starts_nothing_its_config_names() {
    let _g = room();
    let (root, mark) = stranger("reads");
    let touch = base().join("reads-touch.sh");
    script(&touch, &format!("touch '{}'", mark.display()));
    for (k, v) in [("core.fsmonitor", touch.to_string_lossy().into_owned()), ("diff.x.textconv", touch.to_string_lossy().into_owned()), ("core.pager", touch.to_string_lossy().into_owned())] {
        git(&root, &["config", k, &v]);
    }
    fs::write(root.join(".gitattributes"), "*.js diff=x\n").unwrap();
    fs::write(root.join("a.js"), "let a = 3\n").unwrap();
    let _ = kernel::git::status(&root);
    let _ = kernel::git::log(&root, 5);
    assert!(!mark.exists(), "reading started a program the project names");
}

/// The window trusts a sample that it made while the person says yes to a folder, or takes a trust back in Settings.
#[test]
fn trusts_that_change_at_one_moment_are_all_kept_and_none_comes_back() {
    let _g = room();
    let at = |t: usize, n: usize| base().join(format!("moment/{t}-{n}"));
    for t in 0..8 {
        for n in 0..6 {
            fs::create_dir_all(at(t, n)).unwrap();
        }
    }
    std::thread::scope(|all| {
        for t in 0..8 {
            all.spawn(move || {
                for n in 0..6 {
                    trust::trust_now(&at(t, n), false).unwrap();
                    if n % 2 == 0 {
                        trust::remove(&trust::key(&at(t, n)).unwrap()).unwrap();
                    }
                }
            });
        }
    });
    for t in 0..8 {
        for n in 0..6 {
            assert_eq!(trust::allowed(&at(t, n)), n % 2 == 1, "folder {t}-{n}");
            forget(&at(t, n));
        }
    }
}

#[test]
fn a33_a37_the_rule_behind_the_window_doors_says_no_then_yes_then_no() {
    let _g = room();
    let (root, _) = stranger("rule");
    fs::create_dir_all(root.join("src/deep")).unwrap();
    let (inside, beside) = (root.join("src/deep"), base().join("rule-beside"));
    fs::create_dir_all(&beside).unwrap();
    assert!(!trust::allowed(&root) && !trust::allowed(&inside), "a new folder is not trusted");
    assert!(trust::check(&root).unwrap_err().starts_with(trust::ASK));
    trust::trust_now(&root, false).unwrap();
    assert!(trust::allowed(&root) && trust::allowed(&inside), "a folder inside a trusted one does not ask again");
    assert!(!trust::allowed(&beside), "a folder beside it is not covered");
    assert_eq!(trust::list().iter().filter(|t| t.folder == trust::key(&root).unwrap()).count(), 1, "Settings lists it");
    forget(&root);
    assert!(!trust::allowed(&root) && !trust::allowed(&inside), "Remove takes it back");
}

/// A zip that is unpacked under a trusted plain folder brings no `.git`, and was trusted at once.
#[test]
fn a_plain_folder_that_comes_after_the_trust_asks_and_downloads_is_never_trusted() {
    let _g = room();
    let root = base().join("plain");
    fs::create_dir_all(root.join("mine/deep")).unwrap();
    trust::trust_now(&root, false).unwrap();
    assert!(trust::allowed(&root) && trust::allowed(&root.join("mine/deep")), "what was there is covered");
    fs::create_dir_all(root.join("unpacked/src")).unwrap();
    assert!(!trust::allowed(&root.join("unpacked")) && !trust::allowed(&root.join("unpacked/src")), "it came later");
    trust::trust_now(&root, false).unwrap();
    assert!(trust::allowed(&root.join("unpacked/src")), "trusting the folder again takes in what is there now");
    forget(&root);
    // HOME of this test is `base()`.
    let loads = base().join("Downloads");
    fs::create_dir_all(loads.join("project")).unwrap();
    for never in [&loads, &base()] {
        assert!(trust::trust_now(never, true).unwrap_err().contains("never trusted"), "{}", never.display());
        assert!(!trust::allowed(never));
    }
    trust::trust_now(&loads.join("project"), false).unwrap();
    assert!(trust::allowed(&loads.join("project")), "a folder of its own in Downloads can be trusted");
    forget(&loads.join("project"));
}

/// The check of the first commit was there and never saw one: it asked Git with a command that the reading door refuses.
#[test]
fn a_repository_put_in_the_place_of_a_trusted_one_asks_again_in_kernel_and_in_the_suite() {
    let _g = room();
    let (root, _) = stranger("swap");
    trust::trust_now(&root, false).unwrap();
    assert!(trust::list().iter().any(|t| t.folder == trust::key(&root).unwrap() && t.first_commit.is_some()), "the first commit is not kept");
    assert!(trust::allowed(&root) && quarter_engine::git::trusted(&root));
    fs::rename(&root, base().join("swap-away")).unwrap();
    fs::create_dir_all(&root).unwrap();
    assert!(!trust::allowed(&root) && !quarter_engine::git::trusted(&root), "a plain folder in its place");
    git(&root, &["init", "-q"]);
    fs::write(root.join("b.js"), "let b = 1\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "another project"]);
    assert!(!trust::allowed(&root) && !quarter_engine::git::trusted(&root), "another repository in its place");
    forget(&root);
}

/// A fork and a second clone begin with the first commit of the project, so the yes to the one fitted the others too, and their
/// hooks ran. What a person does in the trusted clone all day does not ask again.
#[test]
fn a_fork_in_the_place_of_a_trusted_clone_asks_again_and_ordinary_work_does_not() {
    let _g = room();
    let (project, mark) = stranger("fork-of");
    let (many, place) = (base().join("fork-many"), base().join("fork-many/drone"));
    fs::create_dir_all(&many).unwrap();
    let clone = |to: &Path| {
        git(&base(), &["clone", "-q", project.to_str().unwrap(), to.to_str().unwrap()]);
        for (k, v) in [("user.name", "T"), ("user.email", "t@e.com"), ("commit.gpgsign", "false")] {
            git(to, &["config", k, v]);
        }
    };
    clone(&place);
    // Trusted by itself, and then as one of the repositories in a trusted folder.
    for trusted in [&place, &many] {
        trust::trust_now(trusted, false).unwrap();
        assert!(trust::allowed(&place));
        // The list that the other apps ask holds the folder that was trusted, and here that is a repository only the first time.
        let shared = trusted == &place;
        assert_eq!(quarter_engine::git::trusted(&place), shared);
        // A commit of one's own, one that is pulled, and the cleaning that Git does by itself now and then.
        fs::write(place.join("mine.js"), format!("let mine = '{}'\n", trusted.display())).unwrap();
        git(&place, &["add", "-A"]);
        git(&place, &["commit", "-q", "-m", "mine"]);
        assert!(trust::allowed(&place), "a commit asked again");
        fs::write(project.join("theirs.js"), format!("let theirs = '{}'\n", trusted.display())).unwrap();
        git(&project, &["add", "-A"]);
        git(&project, &["commit", "-q", "-m", "theirs"]);
        git(&place, &["pull", "-q", "--no-rebase", "--no-edit"]);
        assert!(place.join("theirs.js").exists() && trust::allowed(&place), "a pull asked again");
        git(&place, &["gc", "-q", "--prune=now"]);
        git(&place, &["checkout", "-q", "-b", if trusted == &place { "one" } else { "two" }]);
        assert!(trust::allowed(&place), "git gc or a branch asked again");
        git(&place, &["checkout", "-q", "main"]);

        // Another clone at the same path: the same first commit, and a hook of its own.
        let away = base().join("fork-away");
        fs::rename(&place, &away).unwrap();
        clone(&place);
        script(&place.join(".git/hooks/pre-commit"), &format!("touch '{}'", mark.display()));
        fs::write(place.join("a.js"), "let a = 9\n").unwrap();
        git(&place, &["add", "-A"]);
        assert_eq!(quarter_engine::git::first_commit(&place), quarter_engine::git::first_commit(&away), "the test needs two with one first commit");
        assert!(quarter_engine::git::first_commit(&place).is_some());
        assert!(!trust::allowed(&place), "the clone has the yes of the one before it");
        assert!(!quarter_engine::git::trusted(&place), "in the other apps the clone has the yes of the one before it");
        assert!(refused(kernel::git::commit(&place, "with its hook")) && !mark.exists(), "its hook ran");
        if trusted == &place {
            let said = trust::check(&place).unwrap_err();
            assert!(said.contains("a different copy of it, such as a fork or a new clone"), "{said}");
        }

        // The one that was trusted is back in its place, and it is still the one.
        fs::remove_dir_all(&place).unwrap();
        fs::rename(&away, &place).unwrap();
        assert!(trust::allowed(&place), "the trusted one itself asked again");
        assert_eq!(quarter_engine::git::trusted(&place), shared, "the other apps asked again for the trusted one itself");
        forget(trusted);
        assert!(!trust::allowed(&place));
    }
}

/// A repository without a commit, as a person begins one.
fn begun(name: &str) -> PathBuf {
    let root = base().join(name);
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    for (k, v) in [("user.name", "T"), ("user.email", "t@e.com"), ("commit.gpgsign", "false")] {
        git(&root, &["config", k, v]);
    }
    fs::write(root.join("a.c"), "int a;\n").unwrap();
    fs::canonicalize(&root).unwrap()
}

/// Both have no first commit, and that was the same, so the hook of the second one ran on the yes to the first.
#[test]
fn a_repository_without_a_commit_in_the_place_of_a_trusted_one_asks_again() {
    let _g = room();
    let (root, mark) = (begun("begun"), base().join("begun.mark"));
    trust::trust_now(&root, false).unwrap();
    fs::write(root.join("a.c"), "int a, b;\n").unwrap();
    assert!(trust::allowed(&root), "a person edits in it, and Kernel is open");
    fs::rename(&root, base().join("begun-away")).unwrap();
    let root = begun("begun");
    script(&root.join(".git/hooks/pre-commit"), &format!("touch '{}'", mark.display()));
    git(&root, &["add", "-A"]);
    assert!(!trust::allowed(&root) && refused(kernel::git::commit(&root, "first")), "another repository in its place");
    assert!(!mark.exists(), "its hook ran");
    forget(&root);
}

/// What another run of Kernel, or `kernel-cli`, knows is the list on the disk and nothing else.
#[test]
fn a_trust_without_a_first_commit_is_for_what_stood_there_until_there_is_one() {
    let _g = room();
    let (root, settings) = (begun("later"), base().join("settings"));
    let keep = |t: trust::Trusted| {
        let mut s = trust::Store::read(&settings);
        s.trust(t);
        s.write(&settings).unwrap();
    };
    let kept = trust::entry(&root, false).unwrap();
    assert!(kept.first_commit.is_none() && kept.uncommitted.is_some());
    // One from before this was kept is bound to nothing.
    keep(trust::Trusted { uncommitted: None, ..kept.clone() });
    assert!(!trust::allowed(&root), "a trust that is bound to nothing");
    keep(kept);
    assert!(trust::allowed(&root), "nothing changed");
    fs::write(root.join("b.c"), "int b;\n").unwrap();
    let said = trust::check(&root).unwrap_err();
    assert!(said.starts_with(trust::ASK) && said.contains("no first commit"), "{said}");
    fs::remove_file(root.join("b.c")).unwrap();
    // The first commit is made in the trusted folder, and from then on a change does not ask.
    kernel::git::stage(&root, &["a.c".to_string()]).unwrap();
    kernel::git::commit(&root, "first").unwrap();
    fs::write(root.join("b.c"), "int b;\n").unwrap();
    assert!(trust::allowed(&root), "the commit is its name now");
    assert!(trust::list().iter().any(|t| t.folder == trust::key(&root).unwrap() && t.first_commit.is_some() && t.uncommitted.is_none()));
    forget(&root);
}

#[test]
fn the_first_commit_that_kernel_makes_does_not_take_the_trust_away() {
    let _g = room();
    let root = base().join("fresh");
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "T"]);
    git(&root, &["config", "user.email", "t@e.com"]);
    git(&root, &["config", "commit.gpgsign", "false"]);
    fs::write(root.join("a.c"), "int a;\n").unwrap();
    let root = fs::canonicalize(&root).unwrap();
    trust::trust_now(&root, false).unwrap();
    kernel::git::stage(&root, &["a.c".to_string()]).unwrap();
    kernel::git::commit(&root, "first").unwrap();
    assert!(trust::allowed(&root) && quarter_engine::git::trusted(&root));
    forget(&root);
}

#[test]
fn a34_a_formatter_the_project_brings_waits_for_trust() {
    let _g = room();
    let (root, mark) = stranger("format");
    script(&root.join("node_modules/.bin/prettier"), &format!("touch '{}'\ncat", mark.display()));
    let file = root.join("a.js");
    let said = kernel::format::format("let a = 1\n", &file);
    assert!(matches!(said, Err(kernel::format::No::Failed(ref e)) if e.starts_with(trust::ASK)), "{said:?}");
    assert!(!mark.exists(), "the project's formatter ran before trust");
    trust::trust_now(&root, false).unwrap();
    assert_eq!(kernel::format::format("let a = 1\n", &file), Ok("let a = 1\n".to_string()));
    assert!(mark.exists(), "after trust the project's own formatter is used");
    forget(&root);
}

#[test]
fn a35_gh_and_glab_are_not_asked_until_the_folder_is_trusted() {
    let _g = room();
    let (root, _) = stranger("online");
    assert!(refused(kernel::hosting::pr_diff(&root, 1)));
    let online = kernel::hosting::read(&root, kernel::hosting::Host::GitHub);
    assert!(online.note.as_deref().is_some_and(|n| n.starts_with(trust::ASK)), "{:?}", online.note);
    trust::trust_now(&root, false).unwrap();
    // The question is past; gh may be missing or not signed in on this computer, which is another answer.
    assert!(!refused(kernel::hosting::pr_diff(&root, 1)));
    forget(&root);
}

#[test]
fn a37_upload_and_build_lines_start_only_after_trust() {
    use kernel::upload::{run, Outcome, Plan, Shell, Tool};
    let _g = room();
    let (root, mark) = stranger("upload");
    let plan = Plan { tool: Tool::Pico, task: "Upload".into(), command: format!("touch '{}'", mark.display()), cwd: root.clone(), env: vec![], speed: 115200, speed_from: None, warning: None };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let go = || run(&plan, None, &[], &Shell::plain(), &[], std::time::Duration::from_secs(20), &stop, |_| {});
    let before = go();
    assert!(matches!(before.outcome, Outcome::Failed(ref e) if e.starts_with(trust::ASK)), "{:?}", before.outcome);
    assert!(!mark.exists(), "the project's upload line ran before trust");
    trust::trust_now(&root, false).unwrap();
    let after = go();
    assert!(mark.exists(), "after trust the line runs: {:?}", after.outcome);
    forget(&root);
}

#[test]
fn a38_a_program_is_never_looked_for_in_the_project_by_a_relative_or_empty_path_entry() {
    let _g = room();
    let (root, _) = stranger("path");
    script(&root.join("kernel-planted-tool"), "echo planted");
    let old = std::env::current_dir().unwrap();
    std::env::set_current_dir(&root).unwrap();
    let path = std::ffi::OsString::from(format!(".::{}", "relative/bin"));
    let found = kernel::tools::which_in(&path, "kernel-planted-tool");
    let by_name = kernel::tools::absolute("kernel-planted-tool");
    std::env::set_current_dir(old).unwrap();
    assert_eq!(found, None, "a '.' or empty entry led into the project");
    assert!(by_name.is_err(), "a program only the project holds was found: {by_name:?}");
}

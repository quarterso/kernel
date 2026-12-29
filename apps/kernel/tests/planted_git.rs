//! A38 on Windows: a program started by bare name is looked for in the current folder first, so a `git.exe` that a
//! project brings could run. Kernel's Git door must start the real Git, by its full path, never the planted one.
//! Runs only on Windows (cross-built on the test computer, run on its Windows side). It writes only inside its own new folder
//! under QUARTER_TEST_DIR (for example C:\Work\planted-test), or the system's temp folder when that is not set, copies
//! Windows' own hostname.exe there under other names, and removes the folder at the end. It touches no other path.

/// The commit this test program was built from, so the test computer's room can tell it is this job's own build (the room
/// hands out only programs that carry the job's commit).
/// Where the test may write: QUARTER_TEST_DIR, else the system's temp folder.
#[allow(dead_code)]
fn base() -> std::path::PathBuf {
    std::env::var_os("QUARTER_TEST_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

#[used]
static BUILT_FROM: &str = match option_env!("QUARTER_COMMIT") {
    Some(c) => c,
    None => "unknown",
};

#[test]
fn says_which_commit_it_was_built_from() {
    println!("planted_git built from {BUILT_FROM}");
    assert!(!BUILT_FROM.is_empty());
}

#[cfg(windows)]
#[test]
fn a_git_exe_inside_the_project_is_never_started() {
    use std::path::PathBuf;
    let dir = base().join(format!("kernel-planted-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A harmless program of Windows under the name git.exe: if it ran, the answer would be a computer name.
    let windows = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
    std::fs::copy(windows.join("System32").join("hostname.exe"), dir.join("git.exe")).unwrap();
    // A project of its own, made through the door, and a question that only reads. The read door refuses "--version",
    // which is no reading command: asked that, it gave no answer at all, and this test failed on Windows for that reason
    // on 22 December 2026. Real Git answers ".git"; the planted one would print the name of the computer.
    let made = quarter_engine::git::works(&dir).run(&["init", "-q"]);
    let said = quarter_engine::git::reads(&dir).text(&["rev-parse", "--git-dir"]);
    let computer = std::env::var("COMPUTERNAME").unwrap_or_default().to_lowercase();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(made.is_ok_and(|s| s.code == 0), "Git could not make a project in {}", dir.display());
    let said = said.expect("the door gave no answer");
    assert_eq!(said.trim(), ".git", "the planted git.exe ran, or another Git answered: {said:?}");
    assert!(computer.is_empty() || !said.to_lowercase().contains(&computer), "the planted git.exe ran: {said:?}");
}

/// The same for gh, glab, cargo and any other program: one that only the project's folder holds is never started by its
/// bare name, and the full path Kernel finds for gh never leads into the project.
#[cfg(windows)]
#[test]
fn a_program_only_the_project_holds_is_never_started_by_its_bare_name() {
    use std::path::PathBuf;
    let dir = base().join(format!("kernel-planted-any-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let windows = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()));
    for name in ["kernel-planted-probe.exe", "gh.exe", "glab.exe", "cargo.exe"] {
        std::fs::copy(windows.join("System32").join("hostname.exe"), dir.join(name)).unwrap();
    }
    let r = quarter_engine::process::ProcessRunner { cwd: Some(dir.clone()), ..quarter_engine::process::ProcessRunner::new("kernel-planted-probe") };
    let ran = r.run(&[]).is_ok();
    let gh = kernel::tools::absolute("gh").ok();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ran, "a program in the project's folder was started by its bare name");
    assert!(gh.is_none_or(|p| !p.to_lowercase().contains("kernel-planted-any")), "gh was found inside the project");
}

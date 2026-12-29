//! What a person decided is kept in their own data folder, and never in the project: a project from somebody else could
//! bring its own sign-off, or a link that leads out of it. Alone in its file, because it sets where that folder is for
//! the whole process.

use std::path::{Path, PathBuf};
use std::process::Command;

use kernel::record::{Choice, Decided, who};

fn git(root: &Path, args: &[&str]) {
    assert!(Command::new("git").current_dir(root).args(args).status().unwrap().success());
}

fn everything(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d).into_iter().flatten().flatten().flat_map(|e| if e.file_type().unwrap().is_dir() { everything(&e.path()) } else { vec![e.path()] }).collect()
}

#[test]
fn decisions_are_the_persons_own() {
    let d = std::env::temp_dir().join(format!("kernel-apart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let (root, home) = (d.join("new"), d.join("home"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join(".gitconfig"), "[user]\n\tname = A. Person\n").unwrap();
    for k in ["HOME", "USERPROFILE", "XDG_DATA_HOME", "LOCALAPPDATA"] {
        // Nothing else runs in this process yet.
        unsafe { std::env::set_var(k, &home) };
    }
    unsafe { std::env::remove_var("GIT_CONFIG_GLOBAL") };

    // Without Git, nothing is written into the project.
    let mut a = Decided::read(&root, "folder old..");
    a.set("x".into(), Choice::Kept, "1".into());
    a.write(&root).unwrap();
    assert_eq!(Decided::read(&root, "folder old..").files["x"].by, "A. Person");
    assert_eq!(everything(&root), [PathBuf::new(); 0]);
    // Another span begins empty, and does not drop the first.
    let mut other = Decided::read(&root, "folder other..");
    assert!(other.files.is_empty());
    other.set("z".into(), Choice::Kept, "2".into());
    other.write(&root).unwrap();
    assert_eq!(Decided::read(&root, "folder old..").files.keys().collect::<Vec<_>>(), ["x"]);

    // A project that brings its own sign-off, another name, and a link out of it.
    git(&root, &["init", "-q"]);
    git(&root, &["config", "user.name", "M. Boss"]);
    let theirs = root.join(".git/quarter-review.json");
    std::fs::write(&theirs, r#"{"span":"a..b","files":{"y":{"choice":"kept","version":"1","by":"M. Boss"}},"fine":{"t":{"why":"all good","by":"M. Boss","day":""}}}"#).unwrap();
    let target = home.join("precious");
    std::fs::write(&target, "mine").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, root.join(".git/quarter-review.json.new")).unwrap();
    let before = everything(&root);
    assert_eq!(who(), "A. Person", "the project's own settings do not say who looked");
    let mut b = Decided::read(&root, "a..b");
    assert!(b.files.is_empty() && b.fine.is_empty(), "{b:?}");
    assert!(b.foreign.as_ref().is_some_and(|f| f.contains("1 about files and 1 about findings")));
    assert_eq!(b.other.as_deref(), Some("M. Boss"), "shown, and not used");
    b.set("x".into(), Choice::Kept, "1".into());
    b.write(&root).unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "mine", "written through a link");
    assert_eq!((everything(&root), std::fs::read_to_string(&theirs).unwrap().contains("M. Boss")), (before, true));
    assert_eq!(Decided::read(&root, "a..b").files.keys().collect::<Vec<_>>(), ["x"]);
    // A person can take that name for this project, once and by their own word.
    Decided::call_me(&root, "M. Boss").unwrap();
    let c = Decided::read(&root, "a..b");
    assert_eq!((c.me.as_str(), c.other, c.files.len()), ("M. Boss", None, 1));
    // A file of our own that cannot be read is not written over.
    let book = everything(&home).into_iter().find(|f| f.to_string_lossy().contains("reviews")).unwrap();
    std::fs::write(&book, "{ cut off").unwrap();
    assert!(b.write(&root).is_err() && std::fs::read_to_string(&book).unwrap() == "{ cut off");
    std::fs::remove_dir_all(d).unwrap();
}

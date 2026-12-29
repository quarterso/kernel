//! Make, rename and delete a file or folder of the project (the file list of the window). Nothing here runs a program of
//! the project, so it asks no trust; it writes only inside the project's own folder, never over a file that is there,
//! and says in words what it refused. Kernel has no way to the system trash, so a delete is asked first and cannot be
//! undone.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

/// What the person is doing, and to what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// The four things that can be done to this file or folder, to choose from.
    Choose(PathBuf),
    /// A new file in this folder.
    NewFile(PathBuf),
    /// A new folder in this folder.
    NewFolder(PathBuf),
    /// A new name for this file or folder.
    Rename(PathBuf),
    /// Another folder of the project for this file or folder.
    Move(PathBuf),
    /// Gone, once it is said what goes.
    Delete(PathBuf),
    /// As the last commit has it, once it is said that what changed since is lost. It may be gone from the folder now.
    PutBack(PathBuf),
}

/// The choices of a right-click on a row: what the button says, and the job it starts. A new file or folder goes into
/// the folder that was pressed, or the folder that holds the file that was pressed.
pub fn choices(path: &Path, is_dir: bool) -> Vec<(&'static str, Job)> {
    let here = if is_dir { path.to_path_buf() } else { path.parent().map(Path::to_path_buf).unwrap_or_default() };
    vec![("New file", Job::NewFile(here.clone())), ("New folder", Job::NewFolder(here)), ("Rename", Job::Rename(path.to_path_buf())), ("Move", Job::Move(path.to_path_buf())), ("Delete", Job::Delete(path.to_path_buf()))]
}

/// The words for a name that the system does not take, or None when it takes it. One part of a path.
fn part_problem(part: &str) -> Option<String> {
    if part.is_empty() {
        return Some("a name cannot be empty".into());
    }
    if part == "." || part == ".." {
        return Some(format!("\"{part}\" is not a name"));
    }
    if part.chars().any(|c| c == '\0' || c.is_control()) {
        return Some("a name cannot hold a control character".into());
    }
    if part.len() > 255 {
        return Some("a name can be 255 bytes at most".into());
    }
    if part.eq_ignore_ascii_case(".git") {
        return Some(".git is kept for Git".into());
    }
    if cfg!(windows) {
        if let Some(c) = part.chars().find(|c| "<>:\"|?*\\".contains(*c)) {
            return Some(format!("Windows does not take {c} in a name"));
        }
        if part.ends_with(' ') || part.ends_with('.') {
            return Some("Windows does not take a name that ends in a space or a dot".into());
        }
        let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
        let reserved = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"];
        if reserved.contains(&stem.as_str()) {
            return Some(format!("{stem} is a name Windows keeps for itself"));
        }
    }
    None
}

/// The nearest folder that is there, for a path that may not be: used to see where it would land once links are followed.
fn real_near(p: &Path) -> Option<PathBuf> {
    p.ancestors().find_map(|a| crate::place::real(a).ok())
}

/// Whether this path, once links are followed, is inside the project's folder.
fn inside(root: &Path, p: &Path) -> bool {
    match (crate::place::real(root), real_near(p)) {
        (Ok(r), Some(n)) => n.starts_with(r),
        _ => false,
    }
}

/// The path of a new thing: `typed` is a name, or a path of names (`src/util/a.c`) from `folder`. Refuses an empty name, a
/// path outside the project, a name the system does not take and anything that is there already.
pub fn place(root: &Path, folder: &Path, typed: &str) -> Result<PathBuf, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Write a name first.".into());
    }
    let shown = |why: String| format!("\"{typed}\" is refused: {why}.");
    if typed.ends_with('/') || (cfg!(windows) && typed.ends_with('\\')) {
        return Err(shown("a name cannot end in a slash".into()));
    }
    let mut at = folder.to_path_buf();
    if !inside(root, folder) || !folder.is_dir() {
        return Err(shown("that folder is not in this project".into()));
    }
    let slashed = if cfg!(windows) { typed.replace('\\', "/") } else { typed.to_string() };
    let path = Path::new(&slashed);
    for c in path.components() {
        match c {
            Component::Normal(n) => {
                let n = n.to_string_lossy();
                if let Some(why) = part_problem(&n) {
                    return Err(shown(why));
                }
                at.push(n.as_ref());
            }
            Component::CurDir => {}
            Component::ParentDir => return Err(shown("it goes out of the project".into())),
            Component::RootDir | Component::Prefix(_) => return Err(shown("it is outside the project".into())),
        }
    }
    if at == folder {
        return Err(shown("that is not a name".into()));
    }
    // A link in the way may lead out of the project.
    if !inside(root, &at) {
        return Err(shown("it would land outside the project".into()));
    }
    // What is there already is never written over, and a file cannot hold a folder.
    for a in at.ancestors().take_while(|a| *a != folder) {
        match fs::symlink_metadata(a) {
            Ok(m) if a == at => {
                let what = if m.is_dir() { "folder" } else { "file" };
                return Err(format!("A {what} called {} is there already. Kernel does not write over it. Pick another name.", rel(root, a)));
            }
            Ok(m) if !m.is_dir() && !a.is_symlink() => return Err(format!("{} is a file, so nothing can be made inside it.", rel(root, a))),
            _ => {}
        }
    }
    Ok(at)
}

/// The path from the project's folder, with forward slashes, for words.
pub fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn why(e: std::io::Error, shown: &str) -> String {
    match e.kind() {
        ErrorKind::AlreadyExists => format!("{shown} is there already. Kernel does not write over it."),
        ErrorKind::PermissionDenied => format!("{shown} was not made: this computer does not let Kernel write there."),
        _ => format!("{shown} was not made: {e}"),
    }
}

/// A new empty file, and the folders above it that are not there yet. Never over a file that is there.
pub fn make_file(root: &Path, folder: &Path, typed: &str) -> Result<PathBuf, String> {
    let at = place(root, folder, typed)?;
    let shown = rel(root, &at);
    if let Some(up) = at.parent() {
        fs::create_dir_all(up).map_err(|e| why(e, &rel(root, up)))?;
    }
    // create_new fails when anything is there, also when it came a moment after the check.
    fs::OpenOptions::new().write(true).create_new(true).open(&at).map_err(|e| why(e, &shown))?;
    Ok(at)
}

/// A new empty folder, and the folders above it that are not there yet.
pub fn make_folder(root: &Path, folder: &Path, typed: &str) -> Result<PathBuf, String> {
    let at = place(root, folder, typed)?;
    let shown = rel(root, &at);
    if let Some(up) = at.parent() {
        fs::create_dir_all(up).map_err(|e| why(e, &rel(root, up)))?;
    }
    fs::create_dir(&at).map_err(|e| why(e, &shown))?;
    Ok(at)
}

/// What stands at `p` is the project's own, and not the project itself or what Git keeps.
fn own(root: &Path, p: &Path) -> Result<(), String> {
    let shown = rel(root, p);
    if p == root || !p.starts_with(root) || !inside(root, p.parent().unwrap_or(p)) {
        return Err(format!("{} is not a file of this project.", p.display()));
    }
    if p.strip_prefix(root).is_ok_and(|r| r.components().any(|c| c.as_os_str() == ".git")) {
        return Err(".git is kept for Git. Kernel does not rename or delete it.".into());
    }
    if fs::symlink_metadata(p).is_err() {
        return Err(format!("{shown} is not there any more."));
    }
    Ok(())
}

/// A new name for a file or folder, in the same folder. Never over something that is there.
pub fn rename(root: &Path, from: &Path, typed: &str) -> Result<PathBuf, String> {
    own(root, from)?;
    let name = typed.trim();
    if name.is_empty() {
        return Err("Write a name first.".into());
    }
    if name.contains('/') || (cfg!(windows) && name.contains('\\')) {
        return Err(format!("\"{name}\" is refused: a new name has no slash in it. To put it in another folder, use Move."));
    }
    if let Some(why) = part_problem(name) {
        return Err(format!("\"{name}\" is refused: {why}."));
    }
    let old = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name == old {
        return Err(format!("{old} is called that already."));
    }
    let to = from.with_file_name(name);
    if let Ok(m) = fs::symlink_metadata(&to) {
        // On a computer that does not tell Name from name, a change of case is the same file.
        let same = crate::place::real(&to).ok().zip(crate::place::real(from).ok()).is_some_and(|(a, b)| a == b) && name.eq_ignore_ascii_case(&old);
        if !same {
            let what = if m.is_dir() { "folder" } else { "file" };
            return Err(format!("A {what} called {name} is there already. Kernel does not write over it. Pick another name."));
        }
    }
    fs::rename(from, &to).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => format!("{old} was not renamed: this computer does not let Kernel change it."),
        _ => format!("{old} was not renamed: {e}"),
    })?;
    Ok(to)
}

/// Moves a file or folder into another folder of the project, which is typed from the project's top (`src/drivers`, and `.` for
/// the top itself). The folder has to be there. Refused, in words and with nothing changed: no folder written, a folder outside
/// the project (also through a link), `.git`, a folder moved into itself, the folder it is in already, and a name that is
/// there already in the folder it is going to. Never over anything.
pub fn move_to(root: &Path, from: &Path, typed: &str) -> Result<PathBuf, String> {
    own(root, from)?;
    let typed = typed.trim();
    if typed.is_empty() {
        return Err("Write the folder to move it to first. A dot is the project's top folder.".into());
    }
    let shown = |why: String| format!("\"{typed}\" is refused: {why}.");
    let slashed = if cfg!(windows) { typed.replace('\\', "/") } else { typed.to_string() };
    let mut dest = root.to_path_buf();
    for c in Path::new(&slashed).components() {
        match c {
            Component::Normal(n) => {
                let n = n.to_string_lossy();
                if let Some(why) = part_problem(&n) {
                    return Err(shown(why));
                }
                dest.push(n.as_ref());
            }
            Component::CurDir => {}
            Component::ParentDir => return Err(shown("it goes out of the project".into())),
            Component::RootDir | Component::Prefix(_) => return Err(shown("it is outside the project".into())),
        }
    }
    if !inside(root, &dest) {
        return Err(shown("it would land outside the project".into()));
    }
    if !dest.is_dir() {
        return Err(format!("There is no folder {} in this project. Make it first, then move the file.", rel(root, &dest)));
    }
    let old = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if from.is_dir() && !from.is_symlink() && (dest == from || dest.starts_with(from) || crate::place::real(&dest).ok().zip(crate::place::real(from).ok()).is_some_and(|(d, f)| d.starts_with(f))) {
        return Err(format!("The folder {} cannot be moved into itself.", rel(root, from)));
    }
    let to = dest.join(&old);
    if from.parent() == Some(dest.as_path()) {
        return Err(format!("{old} is in that folder already."));
    }
    if let Ok(m) = fs::symlink_metadata(&to) {
        let what = if m.is_dir() { "folder" } else { "file" };
        return Err(format!("A {what} called {old} is there already in {}. Kernel does not write over it. Pick another folder.", if dest == root { "the project's top folder".to_string() } else { rel(root, &dest) }));
    }
    fs::rename(from, &to).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => format!("{old} was not moved: this computer does not let Kernel change it."),
        _ => format!("{old} was not moved: {e}"),
    })?;
    Ok(to)
}

/// How much goes with a folder: files, folders, and whether a Git repository is in it. Counts at most `LOOK` things.
fn look_in(dir: &Path, files: &mut usize, folders: &mut usize, repo: &mut bool, seen: &mut usize) {
    const LOOK: usize = 20_000;
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        *seen += 1;
        if *seen > LOOK {
            return;
        }
        let Ok(t) = e.file_type() else { continue };
        if e.file_name() == ".git" {
            *repo = true;
        }
        if t.is_dir() {
            *folders += 1;
            look_in(&e.path(), files, folders, repo, seen);
        } else {
            *files += 1;
        }
    }
}

/// The question before a delete: names what goes, and says it cannot be undone.
pub fn delete_words(root: &Path, p: &Path) -> Result<String, String> {
    own(root, p)?;
    let shown = rel(root, p);
    let meta = fs::symlink_metadata(p).map_err(|e| e.to_string())?;
    if meta.is_dir() && !p.is_symlink() {
        let (mut files, mut folders, mut repo, mut seen) = (0, 0, false, 0);
        look_in(p, &mut files, &mut folders, &mut repo, &mut seen);
        let more = if seen > 20_000 { " (and more)" } else { "" };
        let git = if repo { " A Git repository is inside it: its history goes too." } else { "" };
        let n = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        Ok(format!("Delete the folder {shown} with {} and {}{more}? Kernel has no trash, so this cannot be undone.{git}", n(files, "file", "files"), n(folders, "folder", "folders")))
    } else {
        Ok(format!("Delete the file {shown}? Kernel has no trash, so this cannot be undone."))
    }
}

/// Deletes a file, or a folder with what is in it. A link is removed and what it points to stays.
pub fn delete(root: &Path, p: &Path) -> Result<(), String> {
    own(root, p)?;
    let shown = rel(root, p);
    let meta = fs::symlink_metadata(p).map_err(|e| e.to_string())?;
    let done = if meta.is_dir() && !p.is_symlink() { fs::remove_dir_all(p) } else { fs::remove_file(p) };
    done.map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => format!("{shown} was not deleted: this computer does not let Kernel delete it."),
        _ => format!("{shown} was not deleted: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kernel-fileops-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("src")).unwrap();
        fs::write(d.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
        crate::place::real(&d).unwrap()
    }

    #[test]
    fn a_new_file_and_folder_are_made_and_nothing_is_written_over() {
        let r = project("make");
        let f = make_file(&r, &r.join("src"), "util.c").unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"");
        // The file that is there is kept, whole.
        let e = make_file(&r, &r.join("src"), "main.c").unwrap_err();
        assert!(e.contains("is there already") && e.contains("src/main.c"), "{e}");
        assert_eq!(fs::read_to_string(r.join("src/main.c")).unwrap(), "int main(void) { return 0; }\n");
        // A folder of the same name is not written over either.
        assert!(make_folder(&r, &r, "src").unwrap_err().contains("is there already"));
        // A path of names makes the folders above it.
        let g = make_file(&r, &r, "a/b/c.txt").unwrap();
        assert!(g.is_file() && r.join("a/b").is_dir());
        assert!(make_file(&r, &r, "src/main.c/x").unwrap_err().contains("is a file"));
        let d = make_folder(&r, &r.join("a"), "new").unwrap();
        assert!(d.is_dir());
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn names_that_go_out_or_that_the_system_does_not_take_are_refused_in_words() {
        let r = project("names");
        let outside = r.parent().unwrap().join(format!("kernel-fileops-outside-{}", std::process::id()));
        for (typed, word) in [("", "Write a name first"), ("   ", "Write a name first"), ("../x.c", "out of the project"), ("src/../../x.c", "out of the project"), ("/etc/x.c", "outside the project"), (".", "not a name"), ("a\u{0}b", "control character"), ("n".repeat(300).as_str(), "255 bytes"), (".git", ".git"), ("x/.git/hooks", ".git"), ("dir/", "slash")] {
            let e = make_file(&r, &r, typed).unwrap_err();
            assert!(e.contains(word), "{typed:?}: {e}");
        }
        assert!(!outside.exists(), "nothing was made outside");
        // A link that leads out of the project is not a way out.
        #[cfg(unix)]
        {
            fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, r.join("way")).unwrap();
            let e = make_file(&r, &r, "way/x.c").unwrap_err();
            assert!(e.contains("outside the project"), "{e}");
            assert!(!outside.join("x.c").exists());
            let _ = fs::remove_dir_all(&outside);
        }
        // A folder that is not the project's.
        assert!(make_file(&r, r.parent().unwrap(), "x.c").unwrap_err().contains("not in this project"));
        if cfg!(windows) {
            for typed in ["a:b", "con.txt", "x.", "a?b"] {
                assert!(make_file(&r, &r, typed).is_err(), "{typed}");
            }
        }
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn a_rename_keeps_the_content_and_never_takes_the_place_of_another_file() {
        let r = project("rename");
        fs::write(r.join("src/b.c"), "b\n").unwrap();
        let to = rename(&r, &r.join("src/main.c"), "app.c").unwrap();
        assert_eq!(to, r.join("src/app.c"));
        assert_eq!(fs::read_to_string(&to).unwrap(), "int main(void) { return 0; }\n");
        assert!(!r.join("src/main.c").exists());
        let e = rename(&r, &r.join("src/b.c"), "app.c").unwrap_err();
        assert!(e.contains("is there already"), "{e}");
        assert_eq!(fs::read_to_string(r.join("src/b.c")).unwrap(), "b\n");
        assert_eq!(fs::read_to_string(r.join("src/app.c")).unwrap(), "int main(void) { return 0; }\n");
        assert!(rename(&r, &r.join("src/b.c"), "b.c").unwrap_err().contains("called that already"));
        assert!(rename(&r, &r.join("src/b.c"), "../b.c").unwrap_err().contains("no slash"));
        assert!(rename(&r, &r.join("src/b.c"), " ").unwrap_err().contains("Write a name"));
        assert!(rename(&r, &r.join("src/b.c"), "..").unwrap_err().contains("not a name"));
        assert!(rename(&r, &r.join("src/nothing.c"), "x.c").unwrap_err().contains("not there any more"));
        assert!(rename(&r, &r, "x").unwrap_err().contains("not a file of this project"));
        assert!(rename(&r, r.parent().unwrap(), "x").unwrap_err().contains("not a file of this project"));
        // A folder is renamed with what is in it.
        let d = rename(&r, &r.join("src"), "code").unwrap();
        assert_eq!(fs::read_to_string(d.join("app.c")).unwrap(), "int main(void) { return 0; }\n");
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn a_move_goes_to_another_folder_and_never_over_anything_or_out_of_the_project() {
        let r = project("move");
        fs::create_dir_all(r.join("drivers/uart")).unwrap();
        fs::write(r.join("b.c"), "b\n").unwrap();
        fs::write(r.join("drivers/b.c"), "the b of the drivers\n").unwrap();
        // Into a folder, and back to the top with a dot.
        let to = move_to(&r, &r.join("src/main.c"), "drivers").unwrap();
        assert_eq!(to, r.join("drivers/main.c"));
        assert_eq!(fs::read_to_string(&to).unwrap(), "int main(void) { return 0; }\n");
        assert!(!r.join("src/main.c").exists());
        assert_eq!(move_to(&r, &to, ".").unwrap(), r.join("main.c"));
        assert_eq!(move_to(&r, &r.join("main.c"), "src/").unwrap(), r.join("src/main.c"), "a slash at the end is fine");
        // A name that is there is never written over, a file or a folder.
        let e = move_to(&r, &r.join("b.c"), "drivers").unwrap_err();
        assert!(e.contains("A file called b.c is there already in drivers"), "{e}");
        assert_eq!((fs::read_to_string(r.join("b.c")).unwrap().as_str(), fs::read_to_string(r.join("drivers/b.c")).unwrap().as_str()), ("b\n", "the b of the drivers\n"));
        fs::create_dir_all(r.join("src/drivers")).unwrap();
        assert!(move_to(&r, &r.join("drivers"), "src").unwrap_err().contains("A folder called drivers is there already in src"));
        assert!(r.join("drivers/uart").is_dir());
        // Refused, in words.
        for (typed, word) in [("", "Write the folder"), ("  ", "Write the folder"), ("..", "out of the project"), ("src/../..", "out of the project"), ("/", "outside the project"), ("/tmp", "outside the project"), ("nope", "There is no folder nope"), ("b.c", "There is no folder b.c"), (".git", ".git"), ("a\u{0}b", "control character"), ("src", "is in that folder already")] {
            let from = if typed == "src" { r.join("src/main.c") } else { r.join("b.c") };
            let e = move_to(&r, &from, typed).unwrap_err();
            assert!(e.contains(word), "{typed:?}: {e}");
            assert!(from.exists(), "{typed:?}: the file is where it was");
        }
        // A folder into itself and into what is in it; the project, what is outside and `.git` are not moved at all.
        assert!(move_to(&r, &r.join("drivers"), "drivers/uart").unwrap_err().contains("into itself"));
        assert!(move_to(&r, &r.join("drivers"), "drivers").unwrap_err().contains("in that folder already") || move_to(&r, &r.join("drivers"), "drivers").unwrap_err().contains("into itself"));
        assert!(r.join("drivers/uart").is_dir());
        assert!(move_to(&r, &r, "src").unwrap_err().contains("not a file of this project"));
        assert!(move_to(&r, r.parent().unwrap(), "src").unwrap_err().contains("not a file of this project"));
        fs::create_dir_all(r.join("inner/.git")).unwrap();
        assert!(move_to(&r, &r.join("inner/.git"), "src").unwrap_err().contains(".git is kept"));
        assert!(move_to(&r, &r.join("nothing.c"), "src").unwrap_err().contains("not there any more"));
        // A folder goes with what is in it.
        let to = move_to(&r, &r.join("drivers"), "src/drivers/..").map(|p| p).unwrap_err();
        assert!(to.contains("out of the project") || to.contains("already"), "{to}");
        let to = move_to(&r, &r.join("drivers"), "inner").unwrap();
        assert_eq!(to, r.join("inner/drivers"));
        assert_eq!(fs::read_to_string(r.join("inner/drivers/b.c")).unwrap(), "the b of the drivers\n");
        // A link that leads out of the project is not a way out.
        #[cfg(unix)]
        {
            let outside = r.parent().unwrap().join(format!("kernel-fileops-move-out-{}", std::process::id()));
            fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, r.join("way")).unwrap();
            let e = move_to(&r, &r.join("b.c"), "way").unwrap_err();
            assert!(e.contains("outside the project"), "{e}");
            assert!(!outside.join("b.c").exists() && r.join("b.c").exists());
            let _ = fs::remove_dir_all(&outside);
        }
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn a_delete_names_what_goes_and_removes_only_that() {
        let r = project("delete");
        fs::write(r.join("keep.c"), "k\n").unwrap();
        let q = delete_words(&r, &r.join("src/main.c")).unwrap();
        assert!(q.contains("src/main.c") && q.contains("cannot be undone"), "{q}");
        let q = delete_words(&r, &r.join("src")).unwrap();
        assert!(q.contains("folder src with 1 file and 0 folders") && q.contains("cannot be undone"), "{q}");
        delete(&r, &r.join("src/main.c")).unwrap();
        assert!(!r.join("src/main.c").exists() && r.join("src").is_dir() && r.join("keep.c").is_file());
        delete(&r, &r.join("src")).unwrap();
        assert!(!r.join("src").exists() && r.join("keep.c").is_file());
        assert!(delete(&r, &r.join("src")).unwrap_err().contains("not there any more"));
        assert!(delete(&r, &r).unwrap_err().contains("not a file of this project"));
        assert!(delete(&r, r.parent().unwrap()).is_err());
        fs::create_dir_all(r.join("inner/.git")).unwrap();
        assert!(delete_words(&r, &r.join("inner")).unwrap().contains("history goes too"));
        assert!(delete(&r, &r.join("inner/.git")).unwrap_err().contains(".git is kept"));
        // A link is removed, and what it points to stays.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(r.join("keep.c"), r.join("ln")).unwrap();
            delete(&r, &r.join("ln")).unwrap();
            assert!(!r.join("ln").exists() && r.join("keep.c").is_file());
        }
        let _ = fs::remove_dir_all(&r);
    }

    #[test]
    fn a_right_click_offers_five_things_and_a_file_makes_its_neighbours() {
        let r = Path::new("/p");
        let on_file = choices(&r.join("src/a.c"), false);
        assert_eq!(on_file.iter().map(|c| c.0).collect::<Vec<_>>(), ["New file", "New folder", "Rename", "Move", "Delete"]);
        assert_eq!(on_file[3].1, Job::Move(r.join("src/a.c")));
        assert_eq!(on_file[0].1, Job::NewFile(r.join("src")));
        assert_eq!(choices(&r.join("src"), true)[1].1, Job::NewFolder(r.join("src")));
    }
}

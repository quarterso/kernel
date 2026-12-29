//! The vault against a real repository and real files.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use kernel::vault::{Change, Vault, is_secret};

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        let d = std::env::temp_dir().join(format!("kernel-vault-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("repo")).unwrap();
        let p = Place(d);
        assert!(Command::new("git").args(["init", "-q"]).current_dir(p.repo()).status().unwrap().success());
        p.write(".gitignore", ".env\n*.db*\nout/\nnode_modules/\n");
        p
    }
    fn repo(&self) -> PathBuf {
        self.0.join("repo")
    }
    fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let f = self.repo().join(path);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    }
    fn read(&self, path: &str) -> String {
        String::from_utf8_lossy(&fs::read(self.repo().join(path)).unwrap()).into_owned()
    }
    fn vault(&self) -> Vault {
        Vault::open(&self.0.join("data"), &self.repo())
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn names(v: &Vault, at: &str) -> Vec<(String, Change)> {
    v.differences(at).unwrap().into_iter().map(|d| (d.path, d.change)).collect()
}

#[test]
fn ignored_files_come_back_and_new_ones_are_left_alone() {
    let p = Place::new("back");
    p.write(".env", "TOKEN=old");
    p.write("out/app.bin", "build one");
    p.write("src/main.c", "tracked or not, Git sees it");
    let v = p.vault();
    let kept = v.keep("s-1/0").unwrap();
    assert_eq!(kept.files.keys().collect::<Vec<_>>(), [".env", "out/app.bin"]);
    assert!(names(&v, "s-1/0").is_empty());

    p.write(".env", "TOKEN=new");
    fs::remove_file(p.repo().join("out/app.bin")).unwrap();
    p.write("out/later.bin", "made after");
    assert_eq!(names(&v, "s-1/0"), [(".env".into(), Change::Changed), ("out/app.bin".into(), Change::Gone)]);

    // Now, kept before the put-back, is what a redo goes to.
    v.keep("s-1/1").unwrap();
    let r = v.put_back("s-1/0", &[".env".into(), "out/app.bin".into()]).unwrap();
    assert_eq!((r.done.len(), r.failed.len()), (2, 0));
    assert_eq!((p.read(".env"), p.read("out/app.bin"), p.read("out/later.bin")), ("TOKEN=old".into(), "build one".into(), "made after".into()));
    assert_eq!(names(&v, "s-1/1"), [(".env".into(), Change::Changed)]);
    v.put_back("s-1/1", &[".env".into()]).unwrap();
    assert_eq!(p.read(".env"), "TOKEN=new");
}

#[test]
fn a_database_comes_back_whole_with_its_side_files() {
    let p = Place::new("db");
    let db = |tag: &str| [b"SQLite format 3\0".as_slice(), tag.as_bytes()].concat();
    p.write("app.db", db("one"));
    p.write("app.db-wal", "wal one");
    p.write("app.db-shm", "index");
    let v = p.vault();
    assert!(v.keep("s/0").unwrap().files["app.db"].database);
    // Only the log changed: the database did too.
    p.write("app.db-wal", "wal two and longer");
    assert_eq!(names(&v, "s/0"), [("app.db".into(), Change::Changed)]);
    p.write("app.db", db("two"));
    v.put_back("s/0", &["app.db".into()]).unwrap();
    assert!(p.read("app.db").ends_with("one"));
    assert_eq!(p.read("app.db-wal"), "wal one");
    assert!(!p.repo().join("app.db-shm").exists(), "the index is made again by SQLite");

    // A checkpoint from before the log existed: an old database with a newer log would be broken.
    fs::remove_file(p.repo().join("app.db-wal")).unwrap();
    v.keep("s/1").unwrap();
    p.write("app.db-wal", "a later log");
    v.put_back("s/1", &["app.db".into()]).unwrap();
    assert!(!p.repo().join("app.db-wal").exists());
}

#[test]
fn dependency_folders_are_named_and_not_copied() {
    let p = Place::new("deps");
    p.write("node_modules/a/index.js", "x");
    p.write(".env", "x");
    let c = p.vault().keep("s/0").unwrap();
    assert_eq!(c.files.len(), 1);
    assert_eq!(c.left[0].path, "node_modules/");
    assert!(c.left[0].reason.contains("install again"));
}

#[test]
fn nothing_is_in_the_repository_and_others_cannot_read_it() {
    let p = Place::new("private");
    p.write(".env", "TOKEN=very-secret-value");
    p.vault().keep("s/0").unwrap();
    fn holds(d: &Path, words: &[u8]) -> bool {
        fs::read_dir(d).unwrap().flatten().any(|e| if e.path().is_dir() { holds(&e.path(), words) } else { fs::read(e.path()).unwrap().windows(words.len()).any(|w| w == words) })
    }
    assert!(holds(&p.repo(), b"very-secret-value"), "the file itself has it");
    assert!(!holds(&p.repo().join(".git"), b"very-secret-value"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fn check(d: &Path) {
            for e in fs::read_dir(d).unwrap().flatten() {
                assert_eq!(e.metadata().unwrap().permissions().mode() & 0o077, 0, "{}", e.path().display());
                if e.path().is_dir() {
                    check(&e.path());
                }
            }
        }
        let projects = p.0.join("data/vault");
        check(&projects);
    }
}

#[test]
fn a_bad_record_or_a_damaged_copy_writes_nothing() {
    let p = Place::new("bad");
    p.write(".env", "good");
    let v = p.vault();
    v.keep("s/0").unwrap();
    assert!(v.keep("../x").is_err() && v.keep("").is_err());
    let dir = fs::read_dir(p.0.join("data/vault")).unwrap().next().unwrap().unwrap().path();
    p.write(".env", "later");
    // A copy whose bytes changed is refused.
    let blob = fs::read_dir(fs::read_dir(dir.join("files")).unwrap().next().unwrap().unwrap().path()).unwrap().next().unwrap().unwrap().path();
    fs::write(&blob, "evil").unwrap();
    let r = v.put_back("s/0", &[".env".into()]).unwrap();
    assert_eq!((r.done.len(), r.failed.len()), (0, 1));
    assert_eq!(p.read(".env"), "later");
    // A record that points out of the project is not read at all.
    let record = dir.join("checkpoints/s_0.json");
    fs::write(&record, fs::read_to_string(&record).unwrap().replace("\".env\"", "\"../outside\"")).unwrap();
    assert!(v.differences("s/0").is_none() && v.put_back("s/0", &["../outside".into()]).is_err());
    assert!(!p.0.join("outside").exists());
}

#[test]
#[cfg(unix)]
fn a_folder_that_became_a_link_is_not_followed() {
    let p = Place::new("link");
    p.write("out/a.bin", "one");
    let v = p.vault();
    v.keep("s/0").unwrap();
    fs::remove_dir_all(p.repo().join("out")).unwrap();
    fs::create_dir_all(p.0.join("elsewhere")).unwrap();
    std::os::unix::fs::symlink(p.0.join("elsewhere"), p.repo().join("out")).unwrap();
    let r = v.put_back("s/0", &["out/a.bin".into()]).unwrap();
    assert_eq!(r.done.len(), 0);
    assert!(!p.0.join("elsewhere/a.bin").exists());
}

#[test]
fn the_same_content_is_stored_once_and_secrets_are_marked() {
    let p = Place::new("once");
    p.write("out/a", "same");
    p.write("out/b", "same");
    let v = p.vault();
    for n in 0..3 {
        v.keep(&format!("s/{n}")).unwrap();
    }
    let dir = fs::read_dir(p.0.join("data/vault")).unwrap().next().unwrap().unwrap().path();
    let blobs: usize = fs::read_dir(dir.join("files")).unwrap().flatten().map(|d| fs::read_dir(d.path()).unwrap().count()).sum();
    assert_eq!(blobs, 1);
    assert!(is_secret("a/.env") && is_secret(".env.local") && is_secret("keys/server.pem"));
    assert!(!is_secret("out/app.bin") && !is_secret("environment.md"));
}

/// A folder that came as an archive brings its own `.git/config`, and Git starts the program it names in
/// core.fsmonitor when it lists files (https://git-scm.com/docs/git-config#Documentation/git-config.txt-corefsmonitor).
#[test]
#[cfg(unix)]
fn copying_ignored_files_starts_no_program_the_git_folder_names() {
    use std::os::unix::fs::PermissionsExt;
    let p = Place::new("planted");
    p.write(".env", "TOKEN=old");
    p.write("src/main.c", "int main(void) { return 0; }\n");
    let (tool, ran) = (p.repo().join(".git/planted.sh"), p.repo().join(".git/it-ran"));
    fs::write(&tool, format!("#!/bin/sh\ntouch '{}'\nexit 0\n", ran.display())).unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let git = |args: &[&str]| assert!(Command::new("git").args(args).current_dir(p.repo()).status().unwrap().success());
    git(&["add", "src/main.c", ".gitignore"]);
    git(&["config", "core.untrackedCache", "true"]);
    git(&["config", "core.fsmonitor", tool.to_str().unwrap()]);
    let kept = p.vault().keep("s-1/0").unwrap();
    assert_eq!(kept.files.keys().collect::<Vec<_>>(), [".env"]);
    assert!(!ran.exists(), "keeping copies started the program in core.fsmonitor");
}

/// Files whose makers say they hold a password or a token in plain text, by their fixed names:
/// npm (https://docs.npmjs.com/cli/v11/configuring-npm/npmrc#auth-related-configuration),
/// curl and others (https://everything.curl.dev/usingcurl/netrc.html),
/// PostgreSQL (https://www.postgresql.org/docs/current/libpq-pgpass.html),
/// Git (https://git-scm.com/docs/git-credential-store#FILES),
/// PyPI (https://packaging.python.org/en/latest/specifications/pypirc/),
/// Apache (https://httpd.apache.org/docs/current/programs/htpasswd.html).
/// A draft of one must not be copied beside the settings, and a put-back must mark it.
#[test]
fn the_usual_files_of_passwords_and_tokens_are_known_by_name() {
    for name in [".npmrc", "web/.npmrc", ".netrc", "_netrc", ".pgpass", ".git-credentials", ".pypirc", ".htpasswd"] {
        assert!(is_secret(name), "{name}");
    }
    for name in ["npmrc.md", "src/netrc.rs", "docs/pgpass-notes.txt"] {
        assert!(!is_secret(name), "{name}");
    }
}

/// A checkpoint's copies are the files as they were when it was taken. Keeping again under the same name, by a second
/// press, a window that raced another, or an engine that gave the same name twice, must not put today's files there.
#[test]
fn the_copies_of_a_checkpoint_are_never_written_over() {
    let p = Place::new("over");
    p.write(".env", "TOKEN=old");
    let v = p.vault();
    v.keep("s/0").unwrap();
    p.write(".env", "TOKEN=new");
    assert!(v.keep("s/0").is_err(), "a second keep under the same name replaced the first");
    v.keep("s/1").unwrap();
    v.put_back("s/0", &[".env".into()]).unwrap();
    assert_eq!(p.read(".env"), "TOKEN=old");
}

/// A secret that others may read now is a change, though its content is the same.
#[test]
#[cfg(unix)]
fn permissions_of_an_ignored_file_come_back() {
    use std::os::unix::fs::PermissionsExt;
    let p = Place::new("mode");
    p.write(".env", "TOKEN=old");
    let env = p.repo().join(".env");
    let set = |m: u32| fs::set_permissions(&env, fs::Permissions::from_mode(m)).unwrap();
    set(0o600);
    let v = p.vault();
    v.keep("s/0").unwrap();
    assert!(names(&v, "s/0").is_empty());
    set(0o644);
    assert_eq!(names(&v, "s/0"), [(".env".into(), Change::Permissions)]);
    let r = v.put_back("s/0", &[".env".into()]).unwrap();
    assert!(r.failed.is_empty(), "{:?}", r.failed);
    assert_eq!(fs::metadata(&env).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(p.read(".env"), "TOKEN=old");
    assert!(names(&v, "s/0").is_empty());
}

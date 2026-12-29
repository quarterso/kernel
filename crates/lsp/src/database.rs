//! The project's own compilation database, `compile_commands.json`, and what clangd needs besides it.
//!
//! clangd reads the database by itself, in the places it looks: the folder of a file and each folder
//! above it, and the `build` folder in each of them. What it does not do by itself is ask a cross
//! compiler, such as arm-none-eabi-gcc, where its C library headers are and which target it builds
//! for. It asks only the compilers named in `--query-driver`. Without that, newlib's headers are
//! "not found" and the target's macros are the ones of the computer, not of the chip.

use std::collections::{HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

use crate::flags::{is_compiler, is_cross, makefile_compilers, makefile_in, words};
use crate::paths::PathMap;
use crate::servers::{runs, usual_folders};

/// CMake writes about 2 KB for each file. This is room for a hundred thousand files.
const MAX_DATABASE: u64 = 256 << 20;
/// A real tree names one or two. More is somebody making the list long.
const MAX_DRIVERS: usize = 16;
/// Databases below the opened folder: how deep, how many folder entries are read, and how many databases count.
const MAX_DEPTH: usize = 4;
const MAX_LOOKED: usize = 5000;
const MAX_DATABASES: usize = 8;
/// Where a Linux keeps the programs of its packages. A bare name inside WSL is looked for there.
const LINUX_FOLDERS: &[&str] = &["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin", "/snap/bin"];

/// Where clangd finds the database for files in `root`, nearest first.
pub fn database_for(root: &Path) -> Option<PathBuf> {
    let root = std::path::absolute(root).ok()?;
    root.ancestors()
        .flat_map(|up| [up.join("compile_commands.json"), up.join("build").join("compile_commands.json")])
        .find(|path| path.is_file())
}

/// The database in a folder that somebody chose, such as the build folder of a CMake preset. None until it is there.
pub(crate) fn chosen_in(folder: Option<&Path>) -> Option<PathBuf> {
    folder.map(|dir| dir.join("compile_commands.json")).filter(|path| path.is_file())
}

/// Every database clangd may use for files in `root`: the one it finds from the folder itself, then those of projects in
/// folders below it, as when the opened folder holds firmware/build/compile_commands.json. clangd looks from each file, so
/// it uses those too. Hidden folders, build folders and folders of packages are not looked into.
pub fn databases_for(root: &Path) -> Vec<PathBuf> {
    let Ok(root) = std::path::absolute(root) else { return Vec::new() };
    let mut found: Vec<PathBuf> = database_for(&root).into_iter().collect();
    let mut folders = VecDeque::from([(root, 0)]);
    let mut looked = 0;
    while let Some((dir, depth)) = folders.pop_front() {
        for name in [dir.join("compile_commands.json"), dir.join("build").join("compile_commands.json")] {
            if name.is_file() && !found.contains(&name) {
                found.push(name);
                if found.len() == MAX_DATABASES {
                    return found;
                }
            }
        }
        // Past the limit no folder is read any more, but those already queued are still looked at.
        if depth == MAX_DEPTH || looked > MAX_LOOKED {
            continue;
        }
        let Ok(list) = std::fs::read_dir(&dir) else { continue };
        for item in list.flatten() {
            looked += 1;
            if looked > MAX_LOOKED {
                break;
            }
            // `file_type` does not follow links, so a link back up cannot loop.
            if !item.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            let skip = name.starts_with('.') || matches!(&*name, "node_modules" | "target" | "venv" | "build" | "CMakeFiles" | "_deps");
            if !skip {
                folders.push_back((item.path(), depth + 1));
            }
        }
    }
    found
}

/// The compilers that the databases for `root` name, for `--query-driver`. Only what is a compiler by
/// its name, an executable file, and outside the project: the database is a stranger's file, and a
/// project must not be able to bring the program that clangd then runs.
pub fn query_drivers(root: &Path) -> Vec<PathBuf> {
    query_drivers_with(root, None)
}

/// The same, where the database in the folder `chosen`, when it is there, is the only one that counts.
pub fn query_drivers_with(root: &Path, chosen: Option<&Path>) -> Vec<PathBuf> {
    drivers_with(root, chosen, &Side::here()).into_iter().map(PathBuf::from).collect()
}

/// clangd's arguments for a project in `root`: the usual ones and the compilers to ask. A
/// `--query-driver` the person gave is kept as it is. `map` says where clangd runs. The database in the folder `chosen` wins
/// over every other: clangd looks beside and above each file, and never in build/Debug, so it is told the folder.
pub(crate) fn clangd_args_with(usual: &[String], root: &Path, chosen: Option<&Path>, map: &PathMap) -> Vec<String> {
    let mut args = usual.to_vec();
    let given = |flag: &str| usual.iter().any(|arg| arg.starts_with(flag));
    let chosen = chosen.filter(|dir| !given("--compile-commands-dir") && chosen_in(Some(*dir)).is_some());
    if let Some(dir) = chosen {
        args.push(format!("--compile-commands-dir={}", map.to_server(dir)));
    }
    if given("--query-driver") {
        return args;
    }
    let side = match map {
        PathMap::Wsl { .. } => Side::wsl(map),
        _ => Side::here(),
    };
    let drivers = drivers_with(root, chosen, &side);
    if !drivers.is_empty() {
        args.push(format!("--query-driver={}", drivers.join(",")));
    }
    args
}

/// What the compilers to ask are read from, each file with its size and time: the database of the folder `chosen`, also while
/// it is not there yet, the others, and the Makefile of `root`. When this changes, clangd may have to start again with
/// other arguments.
pub(crate) fn stamp(root: &Path, chosen: Option<&Path>) -> Vec<(PathBuf, u64, Option<SystemTime>)> {
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    chosen
        .map(|dir| dir.join("compile_commands.json"))
        .into_iter()
        .chain(databases_for(&root))
        .chain(makefile_in(&root))
        .map(|path| {
            let meta = std::fs::metadata(&path).ok();
            let (len, time) = meta.map_or((0, None), |m| (m.len(), m.modified().ok()));
            (path, len, time)
        })
        .collect()
}

/// Where clangd runs, as this computer sees it.
pub(crate) struct Side<'a> {
    /// A "command" is split by the rules of Windows, as clangd on Windows splits it.
    windows: bool,
    /// clangd runs in another system, WSL, and the database's paths are Linux ones.
    away: bool,
    /// A path as that side writes it, to one this computer can read.
    local: Box<dyn Fn(&str) -> PathBuf + 'a>,
    /// A path of this computer, as that side writes it.
    server: Box<dyn Fn(&Path) -> Option<String> + 'a>,
    /// The folders a bare name is looked for in, as this computer reads them.
    path: Vec<PathBuf>,
}

impl Side<'static> {
    /// clangd runs on this computer.
    fn here() -> Self {
        let now = std::env::var_os("PATH").unwrap_or_default();
        Side {
            windows: cfg!(windows),
            away: false,
            local: Box::new(|p: &str| PathBuf::from(p)),
            server: Box::new(|p: &Path| p.to_str().map(String::from)),
            path: std::env::split_paths(&now).chain(usual_folders()).collect(),
        }
    }
}

impl<'a> Side<'a> {
    /// clangd runs inside WSL and Kernel on Windows. The database names Linux programs. They are looked at in that Linux,
    /// through its share, `\\wsl.localhost\Ubuntu\usr\bin` for /usr/bin, and never on Windows.
    fn wsl(map: &'a PathMap) -> Self {
        Side {
            windows: false,
            away: true,
            local: Box::new(move |p: &str| map.to_local(p)),
            server: Box::new(move |p: &Path| Some(map.to_server(p))),
            path: LINUX_FOLDERS.iter().map(|folder| map.to_local(folder)).collect(),
        }
    }

    /// The words of a "command", as clangd on that side splits them.
    fn split(&self, command: &str) -> Vec<String> {
        if self.windows { windows_words(command) } else { words(command) }
    }

    fn absolute(&self, name: &str) -> bool {
        if self.away { name.starts_with('/') } else { Path::new(name).is_absolute() }
    }

    fn has_folder(&self, name: &str) -> bool {
        if self.away { name.contains('/') } else { Path::new(name).components().count() > 1 }
    }

    /// Whether the file runs. Through the share of WSL a link of Linux may not be followed, so there a link counts too:
    /// clangd follows it inside Linux.
    fn runs(&self, path: &Path) -> bool {
        runs(path) || (self.away && path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()))
    }
}

/// The compilers that clangd may ask, as clangd writes them, for the project in `root`: those the databases name, and for a
/// project with only a Makefile, its cross compiler.
fn drivers_with(root: &Path, chosen: Option<&Path>, side: &Side) -> Vec<String> {
    let Ok(root) = std::path::absolute(root) else { return Vec::new() };
    let chosen = chosen_in(chosen);
    let alone = chosen.is_some();
    let databases = chosen.map_or_else(|| databases_for(&root), |one| vec![one]);
    let mut found: Vec<String> = Vec::new();
    // Kernel itself gives clangd the commands of a Makefile, with its compiler, for each file that has no database in its
    // folder or above it. A database below, such as one for host unit tests or a vendored library, does not stop that. So
    // the Makefile's compiler is asked unless the opened folder itself has a database. One for another machine is asked; one
    // of this computer is not: clangd knows its headers already.
    if !alone && database_for(&root).is_none() {
        for word in makefile_compilers(&root).iter().filter(|word| is_cross(word)) {
            let mut named = driver(word, &root, &root, &root, side);
            // A folder that is not there, as when it comes from the person's shell, gives clangd the bare name instead.
            if named.is_empty() && side.has_folder(word) {
                let bare = word.rsplit(['/', '\\']).next().unwrap_or(word);
                named = driver(bare, &root, &root, &root, side);
            }
            for driver in named {
                if !found.contains(&driver) {
                    found.push(driver);
                }
            }
        }
    }
    for database in &databases {
        if std::fs::metadata(database).map_or(true, |m| m.len() > MAX_DATABASE) {
            continue;
        }
        let Ok(text) = std::fs::read(database) else { continue };
        let dir = database.parent().unwrap_or(Path::new("/"));
        // The project is the folder of the database, or the one above its build folder.
        let project = match dir.file_name() {
            Some(name) if name == "build" => dir.parent().unwrap_or(dir),
            _ => dir,
        };
        for driver in drivers_in(&text, dir, project, &root, side) {
            if !found.contains(&driver) && found.len() < MAX_DRIVERS {
                found.push(driver);
            }
        }
    }
    found
}

/// The compilers named in the text of a database whose own folder is `dir`. Bare names are looked
/// for in the side's path, as clangd looks for them. Each name is looked at once.
fn drivers_in(text: &[u8], dir: &Path, project: &Path, root: &Path, side: &Side) -> Vec<String> {
    let Ok(Value::Array(entries)) = serde_json::from_slice::<Value>(text) else { return Vec::new() };
    let mut looked = HashSet::new();
    let mut found = Vec::new();
    for entry in &entries {
        let first = match (&entry["arguments"], &entry["command"]) {
            (Value::Array(list), _) => list.first().and_then(Value::as_str).map(str::to_string),
            (_, Value::String(command)) => side.split(command).into_iter().next(),
            _ => None,
        };
        let Some(first) = first.filter(|word| !word.is_empty()) else { continue };
        let folder = entry["directory"].as_str().map_or_else(|| dir.to_path_buf(), |d| (side.local)(d));
        // A relative name means something else in each folder.
        let key = if side.has_folder(&first) && !side.absolute(&first) {
            format!("{}\0{first}", folder.display())
        } else {
            first.clone()
        };
        if !looked.insert(key) {
            continue;
        }
        for driver in driver(&first, &folder, project, root, side) {
            if !found.contains(&driver) && found.len() < MAX_DRIVERS {
                found.push(driver);
            }
        }
        if found.len() == MAX_DRIVERS {
            break;
        }
    }
    found
}

/// The compiler `first`, as clangd writes it, if it may be asked. `folder` is where a relative name starts. Nothing inside
/// the project of the database, or inside the opened folder `root`, is ever named. On Windows a name with its folder and no
/// `.exe` is found as the `.exe`, and then both spellings are named, since clangd may compare either.
fn driver(first: &str, folder: &Path, project: &Path, root: &Path, side: &Side) -> Vec<String> {
    if !is_compiler(first) || first.starts_with(['@', '-', '+']) {
        return Vec::new();
    }
    let exe = |path: &Path| {
        let mut name = path.as_os_str().to_owned();
        name.push(".exe");
        PathBuf::from(name)
    };
    let without_exe = side.windows && !first.to_ascii_lowercase().ends_with(".exe");
    let full = if side.absolute(first) || side.has_folder(first) {
        let full = if side.absolute(first) { tidy(&(side.local)(first)) } else { tidy(&folder.join(first)) };
        if without_exe && !side.runs(&full) && side.runs(&exe(&full)) {
            // Both or none: the `.exe` is the file, and the other is its name.
            let both: Option<Vec<String>> = [full.clone(), exe(&full)].iter().map(|path| allowed(path, project, root, side)).collect();
            return both.unwrap_or_default();
        }
        full
    } else {
        // Windows finds `arm-none-eabi-gcc` as `arm-none-eabi-gcc.exe`, and so does clangd there.
        let names: Vec<String> = if without_exe { vec![first.to_string(), format!("{first}.exe")] } else { vec![first.to_string()] };
        // An empty entry of PATH is the current folder, which is the project.
        let found = side.path.iter().filter(|dir| !dir.as_os_str().is_empty()).flat_map(|dir| names.iter().map(move |n| dir.join(n))).find(|p| side.runs(p));
        let Some(found) = found else { return Vec::new() };
        found
    };
    if !side.runs(&full) {
        return Vec::new();
    }
    allowed(&full, project, root, side).into_iter().collect()
}

/// `full` as clangd writes it, unless it is inside the project or the opened folder, or the text would read as a pattern.
/// Whether it runs is asked by the caller: on Windows the spelling without `.exe` is no file, and is named with the `.exe`.
fn allowed(full: &Path, project: &Path, root: &Path, side: &Side) -> Option<String> {
    let text = (side.server)(full)?;
    // clangd reads the list as patterns, split at commas. On a side that is not Windows a backslash is a pattern's too.
    let special: &[char] = &['*', '?', '[', ']', '{', '}', ','];
    if text.contains(special) || (!side.windows && text.contains('\\')) {
        return None;
    }
    let inside = |at: &Path, place: &Path| {
        at.starts_with(place) || std::fs::canonicalize(at).is_ok_and(|real| std::fs::canonicalize(place).is_ok_and(|p| real.starts_with(p)))
    };
    (!inside(full, project) && !inside(full, root)).then_some(text)
}

/// Splits a "command" as Windows programs split theirs, and so clang's tools on Windows: a backslash is a backslash, except
/// before a quote. Then 2n backslashes are n, and the quote opens or closes; 2n+1 are n and a quote mark. In quotes two
/// quotes are one mark. A single quote is a letter.
pub fn windows_words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut list = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c == '\\' {
            let start = at;
            while at < chars.len() && chars[at] == '\\' {
                at += 1;
            }
            let n = at - start;
            let w = word.get_or_insert_default();
            if chars.get(at) == Some(&'"') {
                w.extend(std::iter::repeat_n('\\', n / 2));
                if n % 2 == 1 {
                    w.push('"');
                    at += 1;
                }
                // With an even count the quote is read next, and opens or closes.
            } else {
                w.extend(std::iter::repeat_n('\\', n));
            }
            continue;
        }
        if c == '"' {
            let w = word.get_or_insert_default();
            if quoted && chars.get(at + 1) == Some(&'"') {
                w.push('"');
                at += 2;
                continue;
            }
            quoted = !quoted;
        } else if !quoted && matches!(c, ' ' | '\t' | '\n' | '\r') {
            list.extend(word.take());
        } else {
            word.get_or_insert_default().push(c);
        }
        at += 1;
    }
    list.extend(word);
    list
}

/// The path without `.` and `..`, without asking the disk.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // With no folder chosen, as every project without CMake presets.
    fn clangd_args(usual: &[String], root: &Path, map: &PathMap) -> Vec<String> {
        clangd_args_with(usual, root, None, map)
    }

    fn drivers_for(root: &Path, side: &Side) -> Vec<String> {
        drivers_with(root, None, side)
    }

    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("quarter-lsp-db-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Place(root)
        }

        fn file(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }

        /// A program that would run, as a compiler does.
        fn program(&self, name: &str) -> PathBuf {
            let path = self.file(name, "#!/bin/sh\nexit 0\n");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            path
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn entry(compiler: &str, file: &str) -> String {
        format!(r#"{{"directory": "/w/build", "command": "{compiler} -DPICO_BOARD=\"pico\" -mcpu=cortex-m0plus -mthumb -o x.o -c {file}", "file": "{file}"}}"#)
    }

    /// The compilers of a database text, for clangd on this computer, with bare names looked for in `path`.
    fn native(text: &[u8], dir: &Path, project: &Path, path: &[PathBuf]) -> Vec<PathBuf> {
        let side = Side { path: path.to_vec(), ..Side::here() };
        drivers_in(text, dir, project, project, &side).into_iter().map(PathBuf::from).collect()
    }

    #[test]
    fn the_database_is_found_where_clangd_looks() {
        let place = Place::new("where");
        let root = place.0.join("pico-examples");
        std::fs::create_dir_all(root.join("blink")).unwrap();
        assert_eq!(database_for(&root), None, "there is none yet");
        // In the build folder, as CMake leaves it.
        let built = place.file("pico-examples/build/compile_commands.json", "[]");
        assert_eq!(database_for(&root), Some(built.clone()));
        // A folder below the project gets the project's.
        assert_eq!(database_for(&root.join("blink")), Some(built));
        // One in the folder itself comes first, as for clangd.
        let own = place.file("pico-examples/compile_commands.json", "[]");
        assert_eq!(database_for(&root), Some(own));
        // A folder called compile_commands.json is no database.
        let other = place.0.join("other");
        std::fs::create_dir_all(other.join("build/compile_commands.json")).unwrap();
        assert_eq!(database_for(&other), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_cross_compiler_of_the_database_is_asked_once() {
        let place = Place::new("cross");
        let gcc = place.program("toolchain/bin/arm-none-eabi-gcc");
        let gpp = place.program("toolchain/bin/arm-none-eabi-g++");
        let root = place.0.join("fw");
        let file = root.join("blink/blink.c");
        let gcc_s = gcc.display().to_string();
        let both = format!(
            "[{}, {}, {{\"directory\": \"/w\", \"arguments\": [\"{}\", \"-c\", \"a.cpp\"], \"file\": \"a.cpp\"}}]",
            entry(&gcc_s, &file.display().to_string()),
            entry(&gcc_s, "/w/other.c"),
            gpp.display(),
        );
        place.file("fw/build/compile_commands.json", &both);
        assert_eq!(query_drivers(&root), [gcc.clone(), gpp.clone()]);
        let args = clangd_args(&["--background-index".to_string()], &root, &PathMap::Native);
        assert_eq!(args, ["--background-index".to_string(), format!("--query-driver={},{}", gcc.display(), gpp.display())]);
        // The person's own choice is kept as it is.
        let own = ["--query-driver=/opt/**/gcc".to_string()];
        assert_eq!(clangd_args(&own, &root, &PathMap::Native), own);
        // No database: nothing is added.
        let alone = place.0.join("alone");
        std::fs::create_dir_all(&alone).unwrap();
        assert_eq!(clangd_args(&["--log=error".to_string()], &alone, &PathMap::Native), ["--log=error"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_bare_name_is_found_on_the_path_and_a_relative_one_from_its_folder() {
        let place = Place::new("bare");
        let gcc = place.program("bin/arm-none-eabi-gcc");
        let clang = place.program("tools/clang-18");
        let root = place.0.join("fw");
        let text = format!(
            "[{}, {}]",
            entry("arm-none-eabi-gcc", "/w/a.c").replace("/w/build", &place.0.join("fw/build").display().to_string()),
            entry("../../tools/clang-18", "/w/b.c").replace("/w/build", &place.0.join("fw/build").display().to_string()),
        );
        let found = native(text.as_bytes(), &root.join("build"), &root, &[place.0.join("empty"), place.0.join("bin")]);
        assert_eq!(found, [gcc, clang]);
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_is_no_compiler_or_lives_in_the_project_is_never_run() {
        let place = Place::new("hostile");
        let root = place.0.join("fw");
        let inside = place.program("fw/tools/arm-none-eabi-gcc");
        let sh = place.program("bin/sh");
        let tidy = place.program("bin/clang-tidy");
        let plain = place.file("bin/gcc", "not a program");
        let starred = place.program("b*n/gcc");
        let comma = place.program("a,b/gcc");
        let names = [inside, sh, tidy, plain, starred, comma, place.0.join("bin/no-such-gcc")];
        let entries: Vec<String> = names.iter().map(|n| entry(&n.display().to_string(), "/w/a.c")).collect();
        let text = format!("[{}]", entries.join(","));
        assert_eq!(native(text.as_bytes(), &root.join("build"), &root, &[]), Vec::<PathBuf>::new());
    }

    #[cfg(unix)]
    #[test]
    fn broken_empty_huge_and_hostile_databases_give_nothing_or_little() {
        let place = Place::new("broken");
        let gcc = place.program("bin/arm-none-eabi-gcc");
        let root = place.0.join("fw");
        let deep = "[".repeat(100_000);
        let cut = format!("[{}", entry(&gcc.display().to_string(), "/w/a.c"));
        let odd = r#"[{"command": 5}, {"arguments": []}, {"arguments": [7]}, {"command": ""}, {"command": "   "}, 3, "x", null]"#;
        for text in ["", "[", "{}", "[1,2]", "null", "\u{0}\u{ff}", deep.as_str(), cut.as_str(), odd] {
            assert_eq!(native(text.as_bytes(), &root, &root, &[]), Vec::<PathBuf>::new(), "{:.40}", text);
        }
        // The pico tree has 7,586 entries and one compiler. Many more, and a hundred compilers, stay small.
        let gcc_s = gcc.display().to_string();
        let many: Vec<String> = (0..50_000).map(|i| entry(&gcc_s, &format!("/w/{i}.c"))).collect();
        let found = native(format!("[{}]", many.join(",")).as_bytes(), &root, &root, &[]);
        assert_eq!(found, [gcc]);
        let mut others = Vec::new();
        for i in 0..100 {
            let p = place.program(&format!("bin{i}/arm-none-eabi-gcc"));
            others.push(entry(&p.display().to_string(), "/w/a.c"));
        }
        let found = native(format!("[{}]", others.join(",")).as_bytes(), &root, &root, &[]);
        assert_eq!(found.len(), 16, "at most 16 compilers are named");
    }

    /// Worked by hand from the rules of Windows (and of LLVM's TokenizeWindowsCommandLine, which clangd on Windows uses for a
    /// "command"): a backslash is itself unless quotes follow; 2n backslashes and a quote are n backslashes and the quote opens
    /// or closes; 2n+1 are n backslashes and a quote mark; in quotes two quotes are one mark; a single quote is a letter.
    #[test]
    fn a_windows_command_keeps_its_backslashes() {
        let split = |text: &str| windows_words(text);
        assert_eq!(split(r"C:\tools\arm\bin\arm-none-eabi-gcc.exe -c a.c"), [r"C:\tools\arm\bin\arm-none-eabi-gcc.exe", "-c", "a.c"]);
        assert_eq!(split(r#""C:\Program Files\Arm\bin\arm-none-eabi-gcc.exe" -DX=1 -c "C:\w\a b.c""#), [r"C:\Program Files\Arm\bin\arm-none-eabi-gcc.exe", "-DX=1", "-c", r"C:\w\a b.c"]);
        assert_eq!(split(r#"gcc -DNAME=\"pico\" -DP="C:\w\\" x"#), ["gcc", r#"-DNAME="pico""#, r"-DP=C:\w\", "x"]);
        assert_eq!(split(r#"a\\\"b "c""d" 'e f' "#), [r#"a\"b"#, r#"c"d"#, "'e", "f'"]);
        assert_eq!(split("  \t"), Vec::<String>::new());
        assert_eq!(split(r#""""#), [""]);
    }

    /// A Windows side, tried here with a folder whose name has a backslash in it, which Linux allows: the command is split the
    /// Windows way, so the backslash stays, and the compiler is found. Split the way of a POSIX shell the backslash is lost.
    #[cfg(unix)]
    #[test]
    fn a_windows_database_names_its_compiler_with_backslashes() {
        let place = Place::new("windows");
        let gcc = place.program(r"pl\ace/bin/arm-none-eabi-gcc");
        let root = place.0.join("fw");
        let gcc_s = gcc.display().to_string();
        let database = serde_json::json!([{"directory": place.0.join("fw/build"), "command": format!("{gcc_s} -mcpu=cortex-m0plus -c a.c"), "file": "a.c"}]);
        place.file("fw/build/compile_commands.json", &database.to_string());
        let side = Side { windows: true, away: false, local: Box::new(|p: &str| PathBuf::from(p)), server: Box::new(|p: &Path| p.to_str().map(String::from)), path: vec![] };
        assert_eq!(drivers_for(&root, &side), [gcc_s]);
    }

    /// clangd inside WSL, Kernel on Windows: the database names Linux paths, and they are looked at in that Linux, through its
    /// share. Here a folder stands for the share: Linux's /usr/bin is share/usr/bin. A compiler that only this computer has
    /// does not count, nor one inside the project, nor one that Linux does not have. What clangd gets is Linux's own path.
    #[cfg(unix)]
    #[test]
    fn inside_wsl_the_compiler_is_looked_for_in_that_linux() {
        let place = Place::new("wsl");
        let share = place.0.join("share");
        place.program("share/usr/bin/arm-none-eabi-gcc");
        place.program("share/usr/bin/arm-none-eabi-g++");
        place.program("share/home/me/fw/tools/arm-none-eabi-gcc");
        let host = place.program("host/bin/riscv64-unknown-elf-gcc");
        let root = share.join("home/me/fw");
        let entry = |command: String| serde_json::json!({"directory": "/home/me/fw/build", "command": command, "file": "/home/me/fw/a.c"});
        let database = serde_json::json!([
            entry("/usr/bin/arm-none-eabi-gcc -c /home/me/fw/a.c".into()),
            entry("arm-none-eabi-g++ -c /home/me/fw/b.cpp".into()),
            entry("../tools/arm-none-eabi-gcc -c /home/me/fw/c.c".into()),
            entry(format!("{} -c /home/me/fw/d.c", host.display())),
            entry("/opt/none/bin/arm-none-eabi-gcc -c /home/me/fw/e.c".into()),
        ]);
        place.file("share/home/me/fw/build/compile_commands.json", &database.to_string());
        let local = |p: &str| share.join(p.trim_start_matches('/'));
        let server = |p: &Path| p.strip_prefix(&share).ok().map(|rest| format!("/{}", rest.display()));
        let side = Side { windows: false, away: true, local: Box::new(local), server: Box::new(server), path: vec![local("/usr/local/bin"), local("/usr/bin")] };
        assert_eq!(drivers_for(&root, &side), ["/usr/bin/arm-none-eabi-gcc", "/usr/bin/arm-none-eabi-g++"]);
    }

    /// The opened folder holds the firmware in a folder below it, with its own build folder, as a repository often does. clangd
    /// finds that database from each file, so its compiler is asked too. One inside the opened folder is not.
    #[cfg(unix)]
    #[test]
    fn a_database_in_a_folder_below_names_its_compiler() {
        let place = Place::new("below");
        let gcc = place.program("toolchain/bin/arm-none-eabi-gcc");
        place.program("repo/tools/bin/arm-none-eabi-gcc");
        let root = place.0.join("repo");
        place.file("repo/firmware/build/compile_commands.json", &format!("[{}]", entry(&gcc.display().to_string(), "/w/a.c")));
        let inside = root.join("tools/bin/arm-none-eabi-gcc").display().to_string();
        place.file("repo/other/compile_commands.json", &format!("[{}]", entry(&inside, "/w/b.c")));
        // A build folder of node or a hidden folder is not a project of its own.
        place.file("repo/.cache/x/compile_commands.json", &format!("[{}]", entry("/usr/bin/cc", "/w/c.c")));
        assert_eq!(query_drivers(&root), [gcc]);
    }

    /// A cross-compiled tree with a Makefile and no database, as STM32CubeMX writes one. Kernel gives clangd the Makefile's
    /// commands itself; the cross compiler they name is asked too. A compiler of the computer is not added for a Makefile:
    /// clangd knows its headers already.
    #[cfg(unix)]
    #[test]
    fn a_makefile_names_its_cross_compiler() {
        let place = Place::new("make");
        let gcc = place.program("st/bin/arm-none-eabi-gcc");
        let root = place.0.join("fw");
        let makefile = format!("GCC_PATH = {}\nPREFIX = arm-none-eabi-\nifdef GCC_PATH\nCC = $(GCC_PATH)/$(PREFIX)gcc\nelse\nCC = $(PREFIX)gcc\nendif\nCFLAGS = -mcpu=cortex-m4 -mthumb\n", place.0.join("st/bin").display());
        place.file("fw/Makefile", &makefile);
        place.file("fw/Core/Src/main.c", "#include <stdio.h>\nint main(void) { return 0; }\n");
        assert_eq!(query_drivers(&root), [gcc]);
        let host = Place::new("make-host");
        let root = host.0.join("course");
        host.file("course/Makefile", "CC = clang\nCFLAGS = -Wall\n");
        assert_eq!(query_drivers(&root), Vec::<PathBuf>::new());
    }

    /// The same Makefile tree with a database of its own below it, for host unit tests, and one of a vendored library. Kernel
    /// still gives clangd the Makefile's commands for Core/Src/main.c, since no database lies above that file, so the cross
    /// compiler is still asked. With a database at the top every file has one, and the Makefile is not read for clangd.
    #[cfg(unix)]
    #[test]
    fn a_makefile_tree_keeps_its_cross_compiler_with_a_database_below() {
        let place = Place::new("make-below");
        let gcc = place.program("st/bin/arm-none-eabi-gcc");
        let cc = place.program("host/bin/cc");
        let root = place.0.join("fw");
        place.file("fw/Makefile", &format!("CC = {}\nCFLAGS = -mcpu=cortex-m4\n", gcc.display()));
        place.file("fw/Core/Src/main.c", "#include <stdio.h>\nint main(void) { return 0; }\n");
        place.file("fw/tests/build/compile_commands.json", &format!("[{}]", entry(&cc.display().to_string(), "/w/t.c")));
        place.file("fw/Drivers/lib/compile_commands.json", "[]");
        let found = query_drivers(&root);
        assert!(found.contains(&gcc), "{found:?}");
        assert!(found.contains(&cc), "{found:?}");
        let top = Place::new("make-top");
        let root = top.0.join("fw");
        top.file("fw/Makefile", &format!("CC = {}\n", gcc.display()));
        top.file("fw/build/compile_commands.json", "[]");
        assert_eq!(query_drivers(&root), Vec::<PathBuf>::new());
    }

    /// Windows finds `C:/st/bin/arm-none-eabi-gcc` as `arm-none-eabi-gcc.exe` when the Makefile or the database writes the
    /// folder and no `.exe`. Tried here on Linux with a side marked Windows. Both spellings are named, the one as written and
    /// the one with `.exe`, so the pattern matches whichever clangd compares.
    #[cfg(unix)]
    #[test]
    fn on_windows_a_compiler_with_its_folder_is_found_with_exe() {
        let place = Place::new("win-exe");
        let gcc = place.program("st/bin/arm-none-eabi-gcc.exe");
        let written = place.0.join("st/bin/arm-none-eabi-gcc").display().to_string();
        let root = place.0.join("fw");
        place.file("fw/Makefile", &format!("GCC_PATH = {}\nCC = $(GCC_PATH)/arm-none-eabi-gcc\n", place.0.join("st/bin").display()));
        let side = || Side { windows: true, away: false, local: Box::new(|p: &str| PathBuf::from(p)), server: Box::new(|p: &Path| p.to_str().map(String::from)), path: vec![] };
        assert_eq!(drivers_for(&root, &side()), [written.clone(), gcc.display().to_string()]);
        // A database that writes it so.
        let other = place.0.join("db");
        place.file("db/build/compile_commands.json", &format!("[{}]", entry(&written, "/w/a.c")));
        assert_eq!(drivers_for(&other, &side()), [written.clone(), gcc.display().to_string()]);
        // Not on a side that is not Windows: there the name is the file.
        let here = Side { path: vec![], ..Side::here() };
        assert_eq!(drivers_for(&other, &here), Vec::<String>::new());
    }

    /// A Makefile whose compiler folder comes from the environment, `$(TOOLCHAIN)/bin/arm-none-eabi-gcc`, reads as
    /// `/bin/arm-none-eabi-gcc` here, which is not there. Kernel then gives clangd the bare name, so the bare name is looked
    /// for in the path, as for any bare name.
    #[cfg(unix)]
    #[test]
    fn a_makefile_compiler_folder_that_is_not_there_falls_back_to_its_name() {
        let place = Place::new("make-env");
        let gcc = place.program("bin/arm-none-eabi-gcc");
        let root = place.0.join("fw");
        place.file("fw/Makefile", "CC = $(QUARTER_NO_SUCH_TOOLCHAIN)/opt-none/bin/arm-none-eabi-gcc\n");
        let side = Side { path: vec![place.0.join("bin")], ..Side::here() };
        assert_eq!(drivers_for(&root, &side), [gcc.display().to_string()]);
    }

    /// A CMake project with the presets Debug and Release, each with a database in its own build folder. clangd finds neither by
    /// itself. With Debug chosen it gets that folder and that compiler, and not the ones of Release.
    #[cfg(unix)]
    #[test]
    fn the_database_of_the_chosen_preset_wins() {
        let place = Place::new("preset");
        let gcc = place.program("a/bin/arm-none-eabi-gcc");
        let other = place.program("b/bin/riscv64-unknown-elf-gcc");
        let root = place.0.join("fw");
        let (debug, release) = (root.join("build/Debug"), root.join("build/Release"));
        place.file("fw/build/Debug/compile_commands.json", &format!("[{}]", entry(&gcc.display().to_string(), "/w/a.c")));
        place.file("fw/build/Release/compile_commands.json", &format!("[{}]", entry(&other.display().to_string(), "/w/a.c")));
        // The one of a plain build from before loses too.
        place.file("fw/build/compile_commands.json", &format!("[{}]", entry(&other.display().to_string(), "/w/a.c")));
        let usual = ["--background-index".to_string()];
        let args = |chosen: Option<&Path>| clangd_args_with(&usual, &root, chosen, &PathMap::Native);
        assert_eq!(args(Some(&debug)), [usual[0].clone(), format!("--compile-commands-dir={}", debug.display()), format!("--query-driver={}", gcc.display())]);
        assert_eq!(args(Some(&release)), [usual[0].clone(), format!("--compile-commands-dir={}", release.display()), format!("--query-driver={}", other.display())]);
        assert_eq!(query_drivers_with(&root, Some(&debug)), [gcc]);
        // A preset that was not built yet changes nothing, and its folder is watched, so that the first build is seen.
        let later = root.join("build/Later");
        assert_eq!(args(Some(&later)), args(None));
        let before = stamp(&root, Some(&later));
        assert_eq!(before[0], (later.join("compile_commands.json"), 0, None));
        place.file("fw/build/Later/compile_commands.json", "[]");
        assert_ne!(stamp(&root, Some(&later)), before);
        // The person's own folder is kept.
        let own = ["--compile-commands-dir=/opt/x".to_string(), "--query-driver=/opt/**/gcc".to_string()];
        assert_eq!(clangd_args_with(&own, &root, Some(&debug), &PathMap::Native), own);
    }

    /// Kernel on Windows, clangd inside WSL: the folder is written as that Linux writes it, as the root is.
    #[cfg(windows)]
    #[test]
    fn the_chosen_folder_is_written_as_wsl_writes_it() {
        let place = Place::new("preset-wsl");
        place.file("fw/build/Debug/compile_commands.json", "[]");
        let (root, map) = (place.0.join("fw"), PathMap::Wsl { share: r"\\wsl.localhost\Ubuntu".into() });
        let debug = root.join("build").join("Debug");
        let args = clangd_args_with(&[], &root, Some(&debug), &map);
        assert_eq!(args, [format!("--compile-commands-dir={}/build/Debug", map.to_server(&root))]);
        assert!(args[0].starts_with("--compile-commands-dir=/mnt/"), "{args:?}");
    }

    /// One folder with more entries than are read, beside the firmware folders. Those are already queued when the limit is
    /// passed, so their databases are still found, whatever order the folder is read in.
    #[test]
    fn a_big_folder_does_not_hide_the_databases_queued_beside_it() {
        let place = Place::new("big");
        let root = place.0.join("repo");
        for i in 0..=MAX_LOOKED {
            place.file(&format!("repo/data/{i}.csv"), "");
        }
        for i in 0..6 {
            place.file(&format!("repo/fw{i}/build/compile_commands.json"), "[]");
        }
        assert_eq!(databases_for(&root).len(), 6, "{:?}", databases_for(&root));
    }
}

//! Whether the code is still the code that was built, checked or tested. A green sign holds for the files as they were
//! when the work began. The window takes a picture of the project's code then, and looks again while the sign is shown.
//!
//! Only the names, times and sizes are looked at, so a look is quick. What counts is source, settings of a build and
//! small data files. What a build makes does not count.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use quarter_search::FileIndex;

/// The last part of the names of files that decide what a build or a test does.
const KINDS: &[&str] = &[
    "c", "h", "cc", "cpp", "cxx", "c++", "hh", "hpp", "hxx", "h++", "inl", "ipp", "tpp", "inc", "ino", "pde", "m", "mm", "s", "asm", "ld", "lds", "icf", "sct", "x", "rs", "go", "py", "pyi", "pyx", "js", "jsx", "ts", "tsx",
    "mjs", "cjs", "mts", "cts", "vue", "svelte", "java", "kt", "kts", "scala", "groovy", "swift", "zig", "rb", "php", "cs", "lua", "v", "sv", "svh", "vh", "vhd", "vhdl", "proto", "dts", "dtsi", "overlay", "ioc", "conf", "cmake", "mk", "mak",
    "gradle", "properties", "toml", "ini", "cfg", "json", "yaml", "yml", "csv", "sh", "bash", "bat", "ps1", "def", "in", "tcc",
];

/// Files without such an ending that count too.
const NAMES: &[&str] = &["makefile", "gnumakefile", "cmakelists.txt", "meson.build", "meson_options.txt", "meson.options", "sconstruct", "sconscript", "justfile", "build.bazel", "kconfig", "sdkconfig", "sdkconfig.defaults", "go.mod"];

/// Files that the tools write by themselves.
const MADE: &[&str] = &["compile_commands.json", "package-lock.json", "npm-shrinkwrap.json", "pnpm-lock.yaml", "ctesttestfile.cmake", "cmake_install.cmake", "coverage.json"];

/// Folders that a tool fills. Only names that no person gives to a folder of source: what is in them never counts.
const FILLED: &[&str] = &["node_modules", "_deps", "CMakeFiles", ".pio", "__pycache__", ".venv", ".git"];

/// Folders whose name a person gives to source too: `src/target/board.c` is the code for a board. One of these is a
/// tool's own only where the tool left its mark: a file inside it, or its project file beside it.
const MARKED: &[(&str, &[&str], &[&str])] = &[("target", &["CACHEDIR.TAG"], &["Cargo.toml", "pom.xml", "build.sbt"]), ("venv", &["pyvenv.cfg"], &[])];

type Stamp = (Option<SystemTime>, u64);

/// The code of a project as it was at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Code {
    root: PathBuf,
    excludes: Vec<String>,
    files: BTreeMap<String, Stamp>,
}

/// Whether this file, by its path from the project's folder, decides what is built or tested.
fn counts(path: &str) -> bool {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    if folders.split('/').any(|f| FILLED.contains(&f)) {
        return false;
    }
    let name = name.to_ascii_lowercase();
    if MADE.contains(&name.as_str()) {
        return false;
    }
    NAMES.contains(&name.as_str()) || name.rsplit_once('.').is_some_and(|(stem, kind)| !stem.is_empty() && KINDS.contains(&kind))
}

/// Whether this file is in a folder that a tool fills, by the marks in the list of all files.
fn in_a_tools_folder(file: &str, all: &HashSet<&str>) -> bool {
    let has = |folder: &str, names: &[&str]| names.iter().any(|n| all.contains(format!("{folder}{n}").as_str()));
    file.match_indices('/').any(|(end, _)| {
        let start = file[..end].rfind('/').map_or(0, |i| i + 1);
        MARKED.iter().any(|(name, inside, beside)| &file[start..end] == *name && (has(&file[..=end], inside) || has(&file[..start], beside)))
    })
}

/// The files of the list that count. A folder that CMake builds in, and the listing that a compiler leaves beside the
/// file it came from, are left out.
fn chosen(files: &[String]) -> Vec<&String> {
    let all: HashSet<&str> = files.iter().map(String::as_str).collect();
    let built: Vec<String> = files
        .iter()
        .filter_map(|f| f.strip_suffix("CMakeCache.txt"))
        .filter(|d| d.ends_with('/') && !all.contains(format!("{d}CMakeLists.txt").as_str()))
        .map(str::to_string)
        .collect();
    let listing = |f: &str| f.strip_suffix(".s").or_else(|| f.strip_suffix(".asm")).is_some_and(|stem| ["c", "cc", "cpp", "elf"].iter().any(|k| all.contains(format!("{stem}.{k}").as_str())));
    files.iter().filter(|f| counts(f) && !in_a_tools_folder(f, &all) && !built.iter().any(|d| f.starts_with(d.as_str())) && !listing(f)).collect()
}

impl Code {
    /// Looks at the code of the folder. `excludes` are the project's own patterns for files that it hides.
    pub fn look(root: &Path, excludes: &[String]) -> Code {
        let index = FileIndex::scan(root, excludes);
        let stamp = |f: &String| std::fs::metadata(root.join(f)).ok().map(|m| (f.clone(), (m.modified().ok(), m.len())));
        Code { root: root.to_path_buf(), excludes: excludes.to_vec(), files: chosen(index.files()).into_iter().filter_map(stamp).collect() }
    }

    /// The same folder, looked at now.
    pub fn again(&self) -> Code {
        Code::look(&self.root, &self.excludes)
    }

    /// After the work: what came to be while it ran was made by it, and is no change. What was there and changed
    /// meanwhile stays a change, as nobody can tell which of the two was built.
    pub fn with_made(mut self, after: &Code) -> Code {
        for (f, s) in &after.files {
            self.files.entry(f.clone()).or_insert(*s);
        }
        self
    }

    /// The files that are not what they were: changed, new or gone.
    pub fn changed(&self, now: &Code) -> Vec<String> {
        let here = self.files.iter().filter(|(f, s)| now.files.get(*f) != Some(*s)).map(|x| x.0);
        let new = now.files.keys().filter(|f| !self.files.contains_key(*f));
        let mut all: Vec<String> = here.chain(new).cloned().collect();
        all.sort();
        all
    }
}

/// What a person reads beside a result that is older than the code. Nothing when nothing changed.
pub fn since(changed: &[String]) -> Option<String> {
    let names = match changed {
        [] => return None,
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, more @ ..] => format!("{a}, {b} and {} more", more.len()),
    };
    Some(format!("The code changed since: {names}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(files: &[(&str, u64)]) -> Code {
        Code { files: files.iter().map(|(f, n)| (f.to_string(), (None, *n))).collect(), ..Code::default() }
    }

    #[test]
    fn what_was_changed_made_new_or_taken_away_is_named() {
        let was = code(&[("a.c", 1), ("b.c", 2), ("c.c", 3)]);
        assert_eq!(was.changed(&was.clone()), Vec::<String>::new());
        assert_eq!(was.changed(&code(&[("a.c", 9), ("b.c", 2), ("d.c", 4)])), ["a.c", "c.c", "d.c"]);
    }

    #[test]
    fn what_the_work_made_is_no_change_and_what_changed_under_it_is_one() {
        let before = code(&[("main.c", 1), ("util.c", 2)]);
        // The build made config.h, and a person saved main.c while it ran.
        let after = code(&[("main.c", 5), ("util.c", 2), ("config.h", 7)]);
        let held = before.with_made(&after);
        assert_eq!(held.changed(&after), ["main.c"]);
        // Later the header that it made is changed by hand.
        assert_eq!(held.changed(&code(&[("main.c", 1), ("util.c", 2), ("config.h", 8)])), ["config.h"]);
    }

    #[test]
    fn the_words_name_the_files() {
        let s = |n: &[&str]| since(&n.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        assert_eq!(s(&[]), None);
        assert_eq!(s(&["a.c"]).as_deref(), Some("The code changed since: a.c."));
        assert_eq!(s(&["a.c", "b.c"]).as_deref(), Some("The code changed since: a.c and b.c."));
        assert_eq!(s(&["a.c", "b.c", "c.c", "d.c"]).as_deref(), Some("The code changed since: a.c, b.c and 2 more."));
    }

    #[test]
    fn source_and_settings_count_and_what_a_build_makes_does_not() {
        for yes in ["main.c", "src/a.h", "startup_stm32.s", "core/Startup.S", "link.ld", "Makefile", "CMakeLists.txt", "src/lib.rs", "Cargo.toml", "tests/case.json", "test_a.py", "sdkconfig", "boards/x.dts", "build.rs"] {
            assert!(counts(yes), "{yes}");
        }
        for no in ["main.o", "prog", "prog.elf", "notes.txt", "README.md", "Cargo.lock", "a/node_modules/b/c.js", "compile_commands.json", "main.d", ".c", "fw.map"] {
            assert!(!counts(no), "{no}");
        }
        let files: Vec<String> = ["CMakeLists.txt", "main.c", "main.s", "startup.s", "out/CMakeCache.txt", "out/gen/config.h", "lib/CMakeCache.txt", "lib/CMakeLists.txt", "lib/x.c"].map(String::from).into();
        assert_eq!(chosen(&files), ["CMakeLists.txt", "main.c", "startup.s", "lib/CMakeLists.txt", "lib/x.c"], "a listing beside its source and a build folder of CMake are made, and a project that builds in place is not");
    }

    #[test]
    fn a_target_folder_of_source_counts_and_one_that_a_tool_fills_does_not() {
        let list = |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
        // Cargo's, at the top and in a project further in, Maven's, sbt's, and one that only its own mark tells.
        for (project, made) in [
            ("Cargo.toml", "target/debug/build/x/out/a.rs"),
            ("fw/Cargo.toml", "fw/target/debug/build/x/out/a.rs"),
            ("pom.xml", "target/generated/A.java"),
            ("build.sbt", "target/a/B.scala"),
            ("target/CACHEDIR.TAG", "target/debug/build/x/out/a.rs"),
            ("venv/pyvenv.cfg", "venv/lib/python3/site.py"),
        ] {
            assert!(!chosen(&list(&[project, made])).iter().any(|f| *f == made), "{made} beside {project} is made");
        }
        // A person's own folders of these names, also inside a project of Cargo.
        for own in ["src/target/board.c", "target/board.h", "src/venv/pump.c", "targets/x.c"] {
            assert_eq!(chosen(&list(&[own])), [own]);
        }
        assert_eq!(chosen(&list(&["Cargo.toml", "src/target/mod.rs"])), ["Cargo.toml", "src/target/mod.rs"]);
    }

    #[test]
    fn lists_templates_and_c_plus_plus_bodies_count() {
        for yes in ["app/errors.def", "config.h.in", "src/ring.tcc"] {
            assert!(counts(yes), "{yes}");
        }
    }

    #[test]
    fn an_edit_in_a_folder_named_target_is_a_change() {
        let dir = std::env::temp_dir().join(format!("kernel-code-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/target")).unwrap();
        std::fs::write(dir.join("src/target/board.c"), "int pin(void) { return 5; }\n").unwrap();
        let was = Code::look(&dir, &[]);
        std::fs::write(dir.join("src/target/board.c"), "int pin(void) { return 13; }\n").unwrap();
        assert_eq!(was.changed(&was.again()), ["src/target/board.c"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_on_disk_is_looked_at_again() {
        let dir = std::env::temp_dir().join(format!("kernel-code-now-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.c"), "int main(void) { return 0; }\n").unwrap();
        std::fs::write(dir.join("Makefile"), "all:\n").unwrap();
        let was = Code::look(&dir, &[]);
        assert_eq!(was.changed(&was.again()), Vec::<String>::new());
        // A program that was built, and notes, are not code.
        std::fs::write(dir.join("prog"), "x").unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        assert_eq!(was.changed(&was.again()), Vec::<String>::new());
        std::fs::write(dir.join("src/main.c"), "int main(void) { return 10; }\n").unwrap();
        assert_eq!(was.changed(&was.again()), ["src/main.c"]);
        std::fs::remove_file(dir.join("src/main.c")).unwrap();
        assert_eq!(was.changed(&was.again()), ["src/main.c"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

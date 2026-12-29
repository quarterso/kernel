//! The course's compiler flags, read from its Makefile, for clangd.
//!
//! A small course folder has a Makefile and no `compile_commands.json`. Without flags clangd would
//! guess, and miss the warnings the assignment is graded with. Nothing here runs a command and
//! nothing is written: the Makefile is only read, and `$(shell ...)` counts as empty.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde_json::{Map, Value, json};

use crate::database::chosen_in;
use crate::paths::PathMap;

const MAX_FILE: u64 = 1 << 20;
/// A variable that doubles itself would grow without end.
const MAX_EXPANDED: usize = 64 << 10;
const MAX_DEPTH: usize = 16;
/// Enough for a course or a startup. A project with more has a real compilation database.
const MAX_SOURCES: usize = 2000;

/// What a Makefile says about compiling C.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MakeFlags {
    /// The compiler's name without its folder, such as "clang".
    pub cc: String,
    /// The compiler as the Makefile writes it, its folder too, such as "/opt/st/bin/arm-none-eabi-gcc".
    pub program: String,
    /// Include folders are full paths. Flags for linking and output are left out.
    pub flags: Vec<String>,
}

/// The flags the Makefile in `root` compiles C with: from `CC`, `CPPFLAGS`, `CFLAGS` and the
/// compile commands. Empty if there is no Makefile.
pub fn compile_flags_from_makefile(root: &Path) -> Vec<String> {
    read_makefile(root, false).map(|found| found.flags).unwrap_or_default()
}

/// The same with the compiler's name, and for C++ (`CXX`, `CXXFLAGS`) if `cpp` is set.
pub fn read_makefile(root: &Path, cpp: bool) -> Option<MakeFlags> {
    let (root, make) = load(root)?;
    Some(make.flags(&root, cpp))
}

/// The compilers that the Makefile in `root` names in CC and CXX, as written there, without their flags.
pub(crate) fn makefile_compilers(root: &Path) -> Vec<String> {
    let Some((_, make)) = load(root) else { return Vec::new() };
    let mut found = Vec::new();
    for name in ["CC", "CXX"] {
        let word = words(&make.expand(&format!("$({name})"), 0)).into_iter().find(|word| is_compiler(word));
        if let Some(word) = word.map(|w| w.trim_start_matches(['@', '-', '+']).to_string())
            && !found.contains(&word)
        {
            found.push(word);
        }
    }
    found
}

fn load(root: &Path) -> Option<(PathBuf, Make)> {
    let root = std::path::absolute(root).ok()?;
    let mut make = Make::default();
    // As make on Windows gives it. A "\" in it would be taken away as in a shell.
    let mut here = root.to_string_lossy().into_owned();
    if cfg!(windows) {
        here = here.strip_prefix(r"\\?\").filter(|h| h.as_bytes().get(1) == Some(&b':')).unwrap_or(&here).replace('\\', "/");
    }
    make.vars.insert("CURDIR".into(), here);
    make.vars.insert("CC".into(), "cc".into());
    make.vars.insert("CXX".into(), "c++".into());
    make.read(&makefile_in(&root)?, &root, 0);
    Some((root, make))
}

/// In the order make looks for them.
pub(crate) fn makefile_in(dir: &Path) -> Option<PathBuf> {
    ["GNUmakefile", "makefile", "Makefile"].iter().map(|name| dir.join(name)).find(|path| path.is_file())
}

pub fn is_makefile(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    matches!(&*name, "GNUmakefile" | "makefile" | "Makefile") || name.ends_with(".mk")
}

#[derive(Default)]
struct Make {
    vars: HashMap<String, String>,
    recipes: Vec<String>,
}

impl Make {
    fn read(&mut self, path: &Path, root: &Path, depth: usize) {
        if depth > 4 || std::fs::metadata(path).map_or(true, |m| m.len() > MAX_FILE) {
            return;
        }
        let Ok(bytes) = std::fs::read(path) else { return };
        let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n").replace("\\\n", " ");
        // One entry per open `if`: is this branch on, and has any branch been on.
        let mut ifs: Vec<(bool, bool)> = Vec::new();
        let mut in_define = false;
        for line in text.lines() {
            let on = ifs.iter().all(|(on, _)| *on);
            if let Some(recipe) = line.strip_prefix('\t') {
                if on && !in_define {
                    self.recipes.push(recipe.to_string());
                }
                continue;
            }
            let line = strip_comment(line).trim();
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            match word {
                "define" => in_define = true,
                "endef" => in_define = false,
                _ if in_define => {}
                "ifeq" | "ifneq" | "ifdef" | "ifndef" => {
                    let on = on && self.test(word, rest);
                    ifs.push((on, on));
                }
                "else" => {
                    let outer = ifs.iter().rev().skip(1).all(|(on, _)| *on);
                    let (next, rest) = rest.trim().split_once(char::is_whitespace).unwrap_or(("", ""));
                    let test = next.is_empty() || self.test(next, rest);
                    if let Some((on, done)) = ifs.last_mut() {
                        *on = outer && !*done && test;
                        *done |= *on;
                    }
                }
                "endif" => drop(ifs.pop()),
                _ if !on => {}
                "include" | "-include" | "sinclude" => {
                    for file in self.expand(rest, 0).split_whitespace() {
                        self.read(&root.join(file), root, depth + 1);
                    }
                }
                _ => self.assign(line),
            }
        }
    }

    fn test(&self, word: &str, rest: &str) -> bool {
        let rest = rest.trim();
        match word {
            "ifdef" | "ifndef" => {
                let set = self.vars.get(rest).is_some_and(|v| !v.is_empty());
                set == (word == "ifdef")
            }
            _ => {
                let (a, b) = match rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
                    Some(inner) => split_at_comma(inner),
                    None => {
                        // ifeq "a" "b"
                        let mut parts = rest.split(['"', '\'']).filter(|p| !p.trim().is_empty());
                        (parts.next().unwrap_or(""), parts.next().unwrap_or(""))
                    }
                };
                (self.expand(a, 0).trim() == self.expand(b, 0).trim()) == (word == "ifeq")
            }
        }
    }

    fn assign(&mut self, line: &str) {
        let line = ["export ", "override "].iter().fold(line, |l, word| l.strip_prefix(word).unwrap_or(l).trim_start());
        let Some(at) = line.find('=') else { return };
        let (left, value) = (&line[..at], line[at + 1..].trim());
        let name = left.trim_end_matches([':', '+', '?', '!']);
        let how = &left[name.len()..];
        let name = name.trim();
        // Spaces or a colon mean a rule, such as `debug: CFLAGS += -g`, which is for one target.
        if name.is_empty() || name.contains(|c: char| c.is_whitespace() || c == ':') || how == "!" {
            return;
        }
        let value = match how {
            // make sets CC itself, so `CC ?= clang` changes nothing there. The same is true here.
            "?" if self.vars.contains_key(name) => return,
            "+" => match self.vars.get(name) {
                Some(old) => format!("{old} {value}"),
                None => value.to_string(),
            },
            ":" | "::" | ":::" => self.expand(value, 0),
            _ => value.to_string(),
        };
        if value.len() <= MAX_EXPANDED {
            self.vars.insert(name.to_string(), value);
        }
    }

    fn expand(&self, text: &str, depth: usize) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            let Some(open) = rest.chars().next() else { break };
            let inner = match open {
                '(' | '{' => {
                    let end = closing(rest);
                    let inner = &rest[1..end];
                    rest = rest.get(end + 1..).unwrap_or("");
                    inner
                }
                _ => {
                    rest = &rest[open.len_utf8()..];
                    if open == '$' {
                        out.push('$');
                        continue;
                    }
                    // `$@`, `$<` and friends are not variables here, so they come out empty.
                    &text[text.len() - rest.len() - open.len_utf8()..text.len() - rest.len()]
                }
            };
            if depth < MAX_DEPTH && out.len() < MAX_EXPANDED {
                out.push_str(&self.value(inner, depth + 1));
            }
        }
        out.push_str(rest);
        // Cut on a character edge; the flags are ASCII words, so the loss does not matter.
        let mut keep = out.len().min(MAX_EXPANDED);
        while !out.is_char_boundary(keep) {
            keep -= 1;
        }
        out.truncate(keep);
        out
    }

    /// `NAME`, or one of the few functions that build include lists.
    fn value(&self, inner: &str, depth: usize) -> String {
        if let Some(args) = inner.strip_prefix("addprefix ") {
            let (prefix, words) = split_at_comma(args);
            let prefix = self.expand(prefix.trim(), depth);
            let words = self.expand(words, depth);
            return words.split_whitespace().map(|word| format!("{prefix}{word}")).collect::<Vec<_>>().join(" ");
        }
        if let Some(args) = inner.strip_prefix("strip ") {
            return self.expand(args, depth);
        }
        if inner.contains(char::is_whitespace) {
            return String::new(); // $(shell ...), $(wildcard ...): never run, never guessed.
        }
        let name = self.expand(inner, depth);
        self.vars.get(&name).map(|value| self.expand(value, depth)).unwrap_or_default()
    }

    fn flags(&self, root: &Path, cpp: bool) -> MakeFlags {
        let var = |name: &str| words(&self.expand(&format!("$({name})"), 0));
        let (cc, own) = if cpp { ("CXX", "CXXFLAGS") } else { ("CC", "CFLAGS") };
        // CC can carry flags too, as in `CC = clang -std=c17`, or a wrapper, as in `ccache gcc`.
        let compiler = var(cc);
        let found = compiler.iter().find(|word| is_compiler(word));
        let cc = found.map_or(if cpp { "c++" } else { "cc" }, |word| base_name(word));
        let program = found.map_or_else(|| cc.to_string(), |word| word.trim_start_matches(['@', '-', '+']).to_string());
        let mut flags = Vec::new();
        keep_flags(&compiler, root, false, &mut flags);
        keep_flags(&var("CPPFLAGS"), root, false, &mut flags);
        let named = var(own);
        keep_flags(&named, root, false, &mut flags);
        for recipe in &self.recipes {
            let command = words(&self.expand(recipe, 0));
            let Some(at) = command.iter().position(|word| is_compiler(word)) else { continue };
            if is_cpp(&command[at]) != cpp {
                continue;
            }
            // Without CFLAGS the first compile command has the flags. With it, a command only adds
            // folders and the language version: `-DDEBUG` in a debug rule is not for every build.
            keep_flags(&command[at..], root, !named.is_empty() || !flags.is_empty(), &mut flags);
        }
        MakeFlags { cc: cc.to_string(), program, flags }
    }
}

/// The index of the bracket that closes the one at 0, or the end.
fn closing(text: &str) -> usize {
    let close = if text.starts_with('(') { b')' } else { b'}' };
    let open = text.as_bytes()[0];
    let mut depth = 0;
    for (at, byte) in text.bytes().enumerate() {
        if byte == open {
            depth += 1;
        } else if byte == close {
            depth -= 1;
            if depth == 0 {
                return at;
            }
        }
    }
    text.len()
}

/// At the first comma that is not inside brackets.
fn split_at_comma(text: &str) -> (&str, &str) {
    let mut depth = 0;
    for (at, byte) in text.bytes().enumerate() {
        match byte {
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth -= 1,
            b',' if depth == 0 => return (&text[..at], &text[at + 1..]),
            _ => {}
        }
    }
    (text, "")
}

fn strip_comment(line: &str) -> &str {
    let mut from = 0;
    while let Some(at) = line[from..].find('#').map(|at| at + from) {
        if !line[..at].ends_with('\\') {
            return &line[..at];
        }
        from = at + 1;
    }
    line
}

/// Splits as the shell does, quotes and backslashes included.
pub(crate) fn words(text: &str) -> Vec<String> {
    let mut list = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', None | Some('"')) => word.get_or_insert_default().extend(chars.next()),
            (c, Some(q)) if c == q => quote = None,
            (c, Some(_)) => word.get_or_insert_default().push(c),
            ('"' | '\'', None) => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (c, None) if c.is_whitespace() => list.extend(word.take()),
            (c, None) => word.get_or_insert_default().push(c),
        }
    }
    list.extend(word);
    list
}

fn base_name(word: &str) -> &str {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    name.strip_suffix(".exe").unwrap_or(name)
}

pub(crate) fn is_compiler(word: &str) -> bool {
    let word = word.trim_start_matches(['@', '-', '+']);
    let name = base_name(word);
    // `clang-18`, `gcc-14` and `arm-none-eabi-gcc` are compilers. `clang-format` is not.
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-');
    // `arm-none-eabi-c++` and `avr-c++` are compilers too.
    matches!(name, "cc" | "c++" | "c99" | "c89")
        || ["gcc", "g++", "clang", "clang++", "c++", "cc"].iter().any(|known| {
            name.strip_suffix(known).is_some_and(|before| before.is_empty() || before.ends_with('-'))
        })
}

/// A compiler for another machine, such as arm-none-eabi-gcc or avr-gcc: its name has the target before it.
pub(crate) fn is_cross(word: &str) -> bool {
    let name = base_name(word);
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-');
    ["gcc", "g++", "clang", "clang++", "c++", "cc"].iter().any(|known| {
        name.strip_suffix(known).is_some_and(|before| before.len() > 1 && before.ends_with('-') && !before.starts_with('-'))
    })
}

fn is_cpp(compiler: &str) -> bool {
    compiler.contains("++")
}

/// Copies the flags that change how code is read. Everything else is dropped on purpose: output and
/// link flags mean nothing to clangd, and a Makefile from a stranger must not be able to load a
/// plugin into it (`-fplugin`, `-Xclang -load`).
fn keep_flags(from: &[String], root: &Path, only_folders: bool, into: &mut Vec<String>) {
    let full = |folder: &str| {
        let folder = Path::new(folder);
        let path = if folder.is_absolute() { folder.to_path_buf() } else { root.join(folder) };
        // Collects away the `.` parts, so `-I.` is the folder itself.
        path.components().collect::<PathBuf>().to_string_lossy().into_owned()
    };
    let mut add = |flag: &[String]| {
        if !into.windows(flag.len()).any(|have| have == flag) {
            into.extend_from_slice(flag);
        }
    };
    let mut from = from.iter().peekable();
    while let Some(word) = from.next() {
        let pair = ["-isystem", "-iquote", "-idirafter", "-include", "-I", "-D", "-U"];
        if let Some(name) = pair.iter().find(|name| word.starts_with(**name)) {
            let joined = &word[name.len()..];
            let value = match joined {
                "" => match from.next() {
                    Some(next) => next.as_str(),
                    None => return,
                },
                _ if *name == "-include" => continue, // `-include-pch` and the like
                joined => joined,
            };
            match *name {
                "-I" => add(&[format!("-I{}", full(value))]),
                "-D" | "-U" if only_folders => {}
                "-D" | "-U" => add(&[format!("{name}{value}")]),
                _ => add(&[name.to_string(), full(value)]),
            }
            continue;
        }
        let keep = if word.starts_with("-std=") || word == "-ansi" {
            true
        } else if only_folders {
            false
        } else {
            let linker = ["-Wl,", "-Wa,", "-Wp,", "-fplugin", "-fpass-plugin", "-fuse-ld", "-flto"];
            let kind = ["-W", "-f", "-m", "-O", "-g", "-pedantic", "-nostdinc", "-ffreestanding", "-pthread"];
            word == "-w" || (kind.iter().any(|k| word.starts_with(k)) && !linker.iter().any(|l| word.starts_with(l)))
        };
        if keep {
            add(std::slice::from_ref(word));
        }
    }
}

/// Compile commands for a project without a compilation database.
///
/// clangd takes a command per file in its settings. That gives each assignment folder its own
/// flags, makes a `.h` file C and not Objective-C++, and lets clangd index files nobody opened, so
/// "go to definition" works across the project. All of it stays in memory.
pub struct Project {
    root: PathBuf,
    /// By the folder of the source file, and whether it is C++.
    known: Mutex<Known>,
    /// The folder whose database clangd is told to use, such as the build folder of a CMake preset.
    chosen: Mutex<Option<PathBuf>>,
}

type Known = HashMap<(PathBuf, bool), Option<(PathBuf, MakeFlags)>>;

impl Project {
    pub fn new(root: &Path) -> Self {
        Project { root: root.to_path_buf(), known: Mutex::default(), chosen: Mutex::default() }
    }

    /// Uses the database in this folder for every file, once it is there.
    pub fn choose(&self, folder: Option<PathBuf>) {
        *self.chosen.lock().unwrap_or_else(|broken| broken.into_inner()) = folder;
    }

    pub fn chosen(&self) -> Option<PathBuf> {
        self.chosen.lock().unwrap_or_else(|broken| broken.into_inner()).clone()
    }

    /// Read the Makefiles again next time.
    pub fn forget(&self) {
        self.lock().clear();
    }

    /// The entry for one file, or `None` if the project says how to compile it.
    pub fn entry(&self, path: &Path, language: &str, map: &PathMap) -> Option<(String, Value)> {
        let cpp = match language {
            "c" => false,
            "cpp" => true,
            _ => return None,
        };
        let dir = path.parent()?;
        if has_database(dir) || chosen_in(self.chosen().as_deref()).is_some() {
            return None;
        }
        let header = path.extension().is_some_and(|e| matches!(&*e.to_string_lossy(), "h" | "hh" | "hpp" | "hxx"));
        let found = self.flags_for(dir, cpp);
        if found.is_none() && !header {
            return None; // clangd's own guess is right for a lone source file.
        }
        let (work, make) = found.unwrap_or_else(|| {
            let cc = if cpp { "c++" } else { "cc" };
            (dir.to_path_buf(), MakeFlags { cc: cc.into(), program: cc.into(), flags: Vec::new() })
        });
        let file = map.to_server(path);
        // A compiler with its folder keeps it, so that clangd asks the same program that Kernel named in --query-driver. A
        // folder that is not there, as one from a variable of the person's shell, gives the bare name, as before.
        let wsl = make.program.starts_with('/') && matches!(map, PathMap::Wsl { .. });
        let there = if wsl { map.to_local(&make.program) } else { work.join(&make.program) };
        let mut exe = there.as_os_str().to_owned();
        exe.push(".exe");
        // Through the share of WSL a link of Linux may not be followed, so a link counts as there.
        let present = |p: &Path| p.is_file() || p.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink());
        let missing = !present(&there) && !(cfg!(windows) && !wsl && present(Path::new(&exe)));
        let first = if !make.program.contains(['/', '\\']) || missing {
            make.cc.clone()
        } else if wsl {
            make.program.clone()
        } else {
            map.to_server(&work.join(&make.program))
        };
        let mut command = vec![first];
        command.extend(for_server(&make, map));
        if header {
            command.push(if cpp { "-xc++-header" } else { "-xc-header" }.into());
        }
        command.push("-c".into());
        command.push(file.clone());
        Some((file, json!({ "workingDirectory": map.to_server(&work), "compilationCommand": command })))
    }

    /// Entries for the project's source files.
    pub fn scan(&self, map: &PathMap) -> Map<String, Value> {
        let mut entries = Map::new();
        let mut folders = vec![(self.root.clone(), 0)];
        let mut looked = 0;
        while let Some((dir, depth)) = folders.pop() {
            let Ok(list) = std::fs::read_dir(&dir) else { continue };
            for item in list.flatten() {
                looked += 1;
                if entries.len() >= MAX_SOURCES || looked > MAX_SOURCES * 20 {
                    return entries;
                }
                let name = item.file_name().to_string_lossy().into_owned();
                // `file_type` does not follow links, so a link back to the top cannot loop.
                let Ok(kind) = item.file_type() else { continue };
                if kind.is_dir() {
                    let skip = name.starts_with('.') || matches!(&*name, "node_modules" | "target" | "build" | "venv");
                    if !skip && depth < 8 {
                        folders.push((item.path(), depth + 1));
                    }
                    continue;
                }
                let language = match name.rsplit_once('.') {
                    Some((_, "c")) => "c",
                    Some((_, "cc" | "cpp" | "cxx")) => "cpp",
                    _ => continue,
                };
                entries.extend(self.entry(&item.path(), language, map));
            }
        }
        entries
    }

    /// Flags for files that no entry covers.
    pub fn fallback(&self, map: &PathMap) -> Vec<String> {
        read_makefile(&self.root, false).map(|make| for_server(&make, map)).unwrap_or_default()
    }

    /// From the nearest Makefile, going up to the project's own folder. A file outside the project,
    /// such as a system header, gets the project's flags.
    fn flags_for(&self, dir: &Path, cpp: bool) -> Option<(PathBuf, MakeFlags)> {
        let key = (dir.to_path_buf(), cpp);
        if let Some(found) = self.lock().get(&key) {
            return found.clone();
        }
        let inside = dir.starts_with(&self.root);
        let found = dir
            .ancestors()
            .take_while(|up| inside && up.starts_with(&self.root))
            .chain((!inside).then_some(&*self.root))
            .find_map(|up| read_makefile(up, cpp).map(|make| (up.to_path_buf(), make)));
        self.lock().insert(key, found.clone());
        found
    }

    fn lock(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|broken| broken.into_inner())
    }
}

/// Where clangd itself looks.
fn has_database(dir: &Path) -> bool {
    dir.ancestors().any(|up| {
        ["compile_commands.json", "build/compile_commands.json", "compile_flags.txt"].iter().any(|name| up.join(name).is_file())
    })
}

fn for_server(make: &MakeFlags, map: &PathMap) -> Vec<String> {
    let mut path_next = false;
    let mut flags: Vec<String> = make
        .flags
        .iter()
        .map(|flag| {
            if std::mem::take(&mut path_next) {
                return map.to_server(Path::new(flag));
            }
            path_next = matches!(&**flag, "-isystem" | "-iquote" | "-idirafter" | "-include");
            match flag.strip_prefix("-I") {
                Some(folder) => format!("-I{}", map.to_server(Path::new(folder))),
                None => flag.clone(),
            }
        })
        .collect();
    // clangd reads the top of a file on its own first. With -pedantic and no #include there, it calls
    // the file empty when it is not.
    flags.push("-Wno-empty-translation-unit".into());
    if !make.cc.contains("clang") {
        // gcc has warnings clang does not know. They are not the student's mistake.
        flags.push("-Wno-unknown-warning-option".into());
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let root = std::env::temp_dir().join(format!("quarter-lsp-flags-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for (file, text) in files {
                let path = root.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            Folder(root)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn flags(name: &str, makefile: &str) -> (Vec<String>, PathBuf) {
        let folder = Folder::new(name, &[("Makefile", makefile)]);
        (compile_flags_from_makefile(&folder.0), folder.0.clone())
    }

    #[test]
    fn a_course_makefile() {
        let text = "\
# C course
SHELL := /bin/sh
CC = clang
CFLAGS = -Wall -Wextra -Wstrict-prototypes -Werror -pedantic \\
         -gdwarf-4   # strict on purpose
LFLAGS = -lm
INCLUDES = -I. -Iinclude
EXEC = hangman

all: $(EXEC)

$(EXEC): $(EXEC).o
\t$(CC) $(LFLAGS) -o $@ $^

%.o: %.c
\t$(CC) $(CFLAGS) $(INCLUDES) -c $<

debug: CFLAGS += -DDEBUG
debug: all
";
        let (flags, root) = flags("course", text);
        let include = |dir: &str| format!("-I{}", root.join(dir).components().collect::<PathBuf>().display());
        let expect: Vec<String> = ["-Wall", "-Wextra", "-Wstrict-prototypes", "-Werror", "-pedantic", "-gdwarf-4"]
            .iter()
            .map(|s| s.to_string())
            .chain([include(""), include("include")])
            .collect();
        assert_eq!(flags, expect);
    }

    #[test]
    fn flags_in_the_command_itself() {
        let (flags, _) = flags("bare", "main: main.c\n\t@gcc -std=c17 -Wall -DN='\"a b\"' -O2 main.c -o main -lm\n\ndebug:\n\tgcc -DDEBUG -std=c17 main.c\n");
        assert_eq!(flags, ["-std=c17", "-Wall", "-DN=\"a b\"", "-O2"]);
    }

    #[test]
    fn conditions_functions_and_includes() {
        let folder = Folder::new(
            "more",
            &[
                ("makefile", "-include config.mk\ninclude common.mk\nifeq ($(MODE),fast)\nCFLAGS += -O3\nelse ifdef STRICT\nCFLAGS += -Wconversion\nelse\nCFLAGS += -Wbad\nendif\nifneq (,$(NOPE))\nCFLAGS += -Wbad\nendif\nexport CPPFLAGS := $(addprefix -I,$(DIRS)) -isystem vendor\nCC = clang-18 -std=c11\n"),
                ("common.mk", "STRICT = 1\nDIRS := a b\nCFLAGS ?= -Wall $(shell touch SHOULD_NOT_EXIST)\n"),
            ],
        );
        let found = read_makefile(&folder.0, false).unwrap();
        assert_eq!(found.cc, "clang-18");
        let at = |dir: &str| folder.0.join(dir).display().to_string();
        let expect = ["-std=c11".into(), format!("-I{}", at("a")), format!("-I{}", at("b")), "-isystem".into(), at("vendor"), "-Wall".into(), "-Wconversion".into()];
        assert_eq!(found.flags, expect);
        assert!(!folder.0.join("SHOULD_NOT_EXIST").exists());
    }

    #[test]
    fn hostile_and_broken_makefiles() {
        let bomb = format!("CFLAGS = $(A1)\n{}A40 = -Wall\n", (1..40).map(|i| format!("A{i} = $(A{0})$(A{0})\n", i + 1)).collect::<String>());
        for text in [
            "CFLAGS = $(CFLAGS) -Wall\n", "CFLAGS = $(", "CFLAGS = $", "CFLAGS = ${a", "= x\n", "endif\nelse\nendif\n",
            "include Makefile\n", "CFLAGS = \"unclosed", "CFLAGS = -I", "define X\n", "CFLAGS = \u{e9}$\u{e9}\n", "ifeq\nifeq (\nifeq (a\n", &bomb,
        ] {
            flags("broken", text);
        }
        let (flags, _) = flags("plugin", "CFLAGS = -fplugin=./evil.so -Xclang -load -Xclang ./evil.so -Wl,-x -Wall -o x -MMD\n");
        assert_eq!(flags, ["-Wall"]);
        assert!(compile_flags_from_makefile(Path::new("/no/such/folder")).is_empty());
    }

    #[test]
    fn each_assignment_gets_its_own_flags() {
        let folder = Folder::new(
            "course-repo",
            &[
                ("asgn1/Makefile", "CC = gcc\nCFLAGS = -Wall\n"), ("asgn1/a.c", ""), ("asgn1/src/b.c", ""),
                ("asgn2/Makefile", "CC = clang\nCFLAGS = -Wextra -Iinc\n"), ("asgn2/c.c", ""), ("asgn2/d.h", ""),
                ("asgn3/compile_commands.json", "[]"), ("asgn3/e.c", ""), ("loose.c", ""), (".git/x.c", ""),
            ],
        );
        let project = Project::new(&folder.0);
        let map = PathMap::Native;
        let entries = project.scan(&map);
        let mut names: Vec<_> = entries.keys().map(|k| k.rsplit(['/', '\\']).next().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["a.c", "b.c", "c.c"]);
        let command = |path: &Path| project.entry(path, "c", &map).unwrap().1["compilationCommand"].to_string();
        assert!(command(&folder.0.join("asgn1/src/b.c")).contains("-Wall"));
        let header = command(&folder.0.join("asgn2/d.h"));
        assert!(header.starts_with(r#"["clang","-Wextra","#) && header.contains("-xc-header"), "{header}");
        assert!(project.entry(&folder.0.join("x.py"), "python", &map).is_none());
    }

    /// The database of the chosen CMake preset has the flags of every file, so the ones of a Makefile beside it are not sent.
    /// While the preset has no database yet, the Makefile's are.
    #[test]
    fn the_database_of_the_chosen_preset_wins_over_a_makefile() {
        let folder = Folder::new("preset", &[("Makefile", "CC = gcc\nCFLAGS = -Wall\n"), ("a.c", ""), ("build/Debug/compile_commands.json", "[]")]);
        let project = Project::new(&folder.0);
        let there = |project: &Project| project.entry(&folder.0.join("a.c"), "c", &PathMap::Native).is_some();
        assert!(there(&project));
        project.choose(Some(folder.0.join("build/Release")));
        assert!(there(&project), "Release was not built yet");
        project.choose(Some(folder.0.join("build/Debug")));
        assert!(!there(&project));
        assert!(project.scan(&PathMap::Native).is_empty());
        project.choose(None);
        assert!(there(&project));
    }

    /// `CC = $(TOOLCHAIN)/bin/arm-none-eabi-gcc` with TOOLCHAIN only in the person's shell reads here as a folder that is not
    /// there. clangd then gets the bare name, which it looks for on its path, and not a program that does not exist. A
    /// compiler whose folder is there keeps it.
    #[test]
    fn a_compiler_folder_that_is_not_there_gives_the_bare_name() {
        let folder = Folder::new(
            "make-env",
            &[("a/Makefile", "CC = $(QUARTER_NO_SUCH_TOOLCHAIN)/opt-none/bin/arm-none-eabi-gcc\n"), ("a/main.c", ""), ("b/Makefile", "CC = $(CURDIR)/st/bin/arm-none-eabi-gcc\n"), ("b/st/bin/arm-none-eabi-gcc", ""), ("b/main.c", "")],
        );
        let map = PathMap::Native;
        let first = |dir: &str| {
            let project = Project::new(&folder.0.join(dir));
            project.entry(&folder.0.join(dir).join("main.c"), "c", &map).unwrap().1["compilationCommand"][0].as_str().unwrap().to_string()
        };
        assert_eq!(first("a"), "arm-none-eabi-gcc");
        // As paths: Windows takes both slashes for the same.
        assert_eq!(PathBuf::from(first("b")), folder.0.join("b/st/bin/arm-none-eabi-gcc"));
    }

    #[test]
    fn names_of_compilers() {
        for yes in ["cc", "gcc", "/usr/bin/clang", "clang-18", "@gcc", "arm-none-eabi-gcc", "g++-14", "clang.exe", "arm-none-eabi-c++", "avr-c++", "arm-none-eabi-cc"] {
            assert!(is_compiler(yes), "{yes}");
        }
        for no in ["clang-format", "clang-tidy", "ccache", "distcc", "echo", "gcc.c", ""] {
            assert!(!is_compiler(no), "{no}");
        }
        for yes in ["arm-none-eabi-gcc", "avr-gcc", "/opt/x/riscv64-unknown-elf-g++", "arm-none-eabi-gcc-14.2.1", r"C:\arm\bin\arm-none-eabi-gcc.exe", "avr-c++"] {
            assert!(is_cross(yes), "{yes}");
        }
        for no in ["gcc", "clang-18", "cc", "c++", "/usr/bin/gcc-14", "clang-format", "-gcc", ""] {
            assert!(!is_cross(no), "{no}");
        }
    }
}

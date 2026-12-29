//! The presets of a CMake project, as STM32CubeMX and others write them: `CMakePresets.json`, and the person's own
//! `CMakeUserPresets.json`. The task list, the list of boards and the build that the window shows all read them here.
//!
//! Three macros are filled in: `${sourceDir}`, `${sourceParentDir}` and `${presetName}`. A preset with a different one, with
//! a `condition`, or with a base that is in an included file is not read, and the reason is said. Nothing is guessed.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::shell::line;
use crate::task::TaskSource;
use crate::{Os, frameworks, io};

/// The project's own file first. The second one sees the first, and not the other way round.
pub const FILES: [&str; 2] = ["CMakePresets.json", "CMakeUserPresets.json"];

/// More bases above each other than this is a mistake, or somebody making the list long.
const MOST_BASES: usize = 64;
/// How many presets of an included file are named.
const MOST_NAMED: usize = 20;
/// A longer name or build folder is no real one. A name can stand in a folder many times, so both have a limit.
const LONGEST: usize = 4096;

/// One configure preset that is not hidden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    /// The build folder with its macros filled in: `./build/Debug` for `${sourceDir}/build/Debug`. A relative one starts at
    /// the project. None when no preset writes one.
    pub folder: Option<String>,
    /// The build preset that goes with it and builds everything.
    pub build: Option<String>,
    /// A toolchain file or a target system is set, so its programs are not for this computer.
    pub cross: bool,
    /// `BOARD` or `PICO_BOARD` of its cache variables.
    pub board: Option<String>,
}

impl Preset {
    /// Configure, then build, each as its words. Only the first one when there is no way to name the build.
    pub fn commands(&self) -> Vec<Vec<String>> {
        let words = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let mut out = vec![words(&["cmake", "--preset", &self.name])];
        match (&self.build, &self.folder) {
            (Some(b), _) => out.push(words(&["cmake", "--build", "--preset", b])),
            (None, Some(d)) => out.push(words(&["cmake", "--build", d])),
            (None, None) => {}
        }
        out
    }

    /// Whether a tool would read the name, or the folder, as an option.
    pub fn looks_like_an_option(&self) -> bool {
        self.commands().iter().any(|c| c.last().is_some_and(|w| w.starts_with('-')))
    }

    /// The build folder of the project in `root`, by its name only: the disk is not asked.
    pub fn path(&self, root: &Path) -> Option<PathBuf> {
        self.folder.as_deref().map(|f| io::join(root, f))
    }

    /// The name of its task that builds.
    pub fn build_task(&self) -> String {
        format!("cmake: build {}", self.name)
    }

    /// Both commands as one shell line. None when it cannot be built, or not without a name that is read as an option.
    pub(crate) fn line(&self, os: Os, more: &[&str]) -> Option<String> {
        let mut all = self.commands();
        if all.len() < 2 || self.looks_like_an_option() {
            return None;
        }
        if let Some(build) = all.last_mut() {
            build.extend(more.iter().map(|w| (*w).to_string()));
        }
        Some(all.iter().map(|c| line(os, c)).collect::<Vec<_>>().join(" && "))
    }
}

/// What the preset files of a project say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Presets {
    pub list: Vec<Preset>,
    /// What was not read, and why, each without a full stop.
    pub left: Vec<String>,
    /// There are presets, also when none of them can be used.
    pub any: bool,
}

/// The presets of the project in `root`. An error when one of the two files cannot be read.
pub fn read(root: &Path) -> Result<Presets, String> {
    let mut files = Vec::new();
    for name in FILES {
        if let Some(text) = io::read_text(&root.join(name)).map_err(|e| format!("{name} cannot be read: {e}"))? {
            files.push((name, text));
        }
    }
    parse(root, &files)
}

/// The same, for a project whose program CMake itself builds. None when it has no presets, and when a different tool builds
/// and loads the program (PlatformIO, ESP-IDF, Zephyr, Arduino, cargo embed, the Pico SDK): that tool says where its build is.
pub fn of(root: &Path) -> Option<Result<Presets, String>> {
    if !FILES.iter().any(|f| root.join(f).is_file()) || !root.join("CMakeLists.txt").is_file() {
        return None;
    }
    let (tasks, drives) = frameworks::tasks(root, Os::current());
    // `memory.x` is also the name of a linker script of a C project: `cargo embed` takes a Cargo.toml.
    let loads = |s: &TaskSource| match s {
        TaskSource::Framework("embedded rust") => root.join("Cargo.toml").is_file(),
        TaskSource::Framework(tool) => matches!(*tool, "pio" | "idf" | "west" | "arduino" | "pico"),
        _ => false,
    };
    if drives || tasks.iter().any(|t| loads(&t.source)) {
        return None;
    }
    match read(root) {
        Ok(p) if !p.any => None,
        said => Some(said),
    }
}

/// One entry of `configurePresets` or `buildPresets`, and the number of its file.
struct Entry<'a> {
    name: &'a str,
    file: usize,
    v: &'a Value,
}

/// The entries of one kind, and where each name is.
struct Kind<'a> {
    all: Vec<Entry<'a>>,
    at: HashMap<&'a str, usize>,
    /// Names that are written more than once: CMake refuses them.
    twice: HashSet<&'a str>,
}

impl<'a> Kind<'a> {
    fn new(files: &'a [(&str, Value)], key: &str) -> Kind<'a> {
        let mut k = Kind { all: Vec::new(), at: HashMap::new(), twice: HashSet::new() };
        for (file, (_, v)) in files.iter().enumerate() {
            for v in v[key].as_array().into_iter().flatten() {
                let Some(name) = v["name"].as_str() else { continue };
                if k.at.contains_key(name) {
                    k.twice.insert(name);
                } else {
                    k.at.insert(name, k.all.len());
                }
                k.all.push(Entry { name, file, v });
            }
        }
        k
    }

    /// The entry itself, then what it inherits, in the order in which a value is looked for: the first base before the second,
    /// and each with its own bases before the next.
    fn chain(&self, at: usize, open: &mut Vec<usize>, out: &mut Vec<usize>) -> Result<(), String> {
        let e = &self.all[at];
        if open.contains(&at) {
            return Err(format!("{} inherits itself", e.name));
        }
        if out.contains(&at) {
            return Ok(());
        }
        if open.len() == MOST_BASES {
            return Err(format!("it inherits through more than {MOST_BASES} presets"));
        }
        out.push(at);
        open.push(at);
        let bases: Vec<&str> = match &e.v["inherits"] {
            Value::String(s) => vec![s.as_str()],
            Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        for base in bases {
            if self.twice.contains(base) {
                return Err(format!("it inherits {base}, which is written more than once"));
            }
            let i = self.at.get(base).copied().filter(|i| self.all[*i].file <= e.file).ok_or_else(|| format!("it inherits {base}, which is not in the files that were read"))?;
            self.chain(i, open, out)?;
        }
        open.pop();
        Ok(())
    }

    fn whole(&self, at: usize) -> Result<Vec<&'a Value>, String> {
        let mut out = Vec::new();
        self.chain(at, &mut Vec::new(), &mut out)?;
        Ok(out.into_iter().map(|i| self.all[i].v).collect())
    }
}

/// The value of a key: of the preset itself, or of the first base that has it. `null` counts as written and says nothing.
fn field<'a>(chain: &[&'a Value], key: &str) -> Option<&'a Value> {
    chain.iter().find_map(|v| v.get(key)).filter(|v| !v.is_null())
}

fn cache<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    let v = &v["cacheVariables"][key];
    v.as_str().or_else(|| v["value"].as_str())
}

fn text_field<'a>(chain: &[&'a Value], key: &str) -> Result<Option<&'a str>, String> {
    match field(chain, key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s).filter(|s| !s.is_empty()).map(String::as_str)),
        Some(_) => Err(format!("its {key} is not a text")),
    }
}

/// `true` always holds. What else a condition says is CMake's to answer, on the computer that builds.
fn no_condition(chain: &[&Value]) -> Result<(), String> {
    match field(chain, "condition") {
        None | Some(Value::Bool(true)) => Ok(()),
        Some(_) => Err("it has a condition, which only CMake can answer".into()),
    }
}

/// A name that goes into a command line. A line break would end the line, and `${` is for a value that Kernel asks for.
fn plain(name: &str, what: &str) -> Result<(), String> {
    if name.len() > LONGEST {
        return Err(format!("its {what} is longer than {LONGEST} bytes"));
    }
    if name.contains(['\n', '\r', '\0']) || name.contains("${") {
        return Err(format!("its {what} has a line break, a zero byte or ${{ in it"));
    }
    Ok(())
}

/// A folder with its macros filled in. `${sourceDir}` at the start becomes `.`, so that the command stays short.
fn fill(text: &str, name: &str, root: &Path) -> Result<String, String> {
    if text.len() > LONGEST {
        return Err(format!("its build folder is longer than {LONGEST} bytes"));
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('$') {
        out += &rest[..i];
        rest = &rest[i..];
        let brace = rest.find('{').filter(|o| rest[1..*o].chars().all(|c| c.is_ascii_alphabetic()));
        let end = brace.and_then(|o| rest[o..].find('}').map(|n| o + n));
        let Some(end) = end else {
            // A dollar sign alone is a letter of the name.
            out.push('$');
            rest = &rest[1..];
            continue;
        };
        let after = &rest[end + 1..];
        let start = out.is_empty();
        let ends = after.is_empty() || after.starts_with(['/', '\\']);
        match &rest[..=end] {
            "${presetName}" => out.push_str(name),
            "${sourceDir}" if start && ends => out.push('.'),
            "${sourceDir}" if start => out.push_str(&root.to_string_lossy()),
            "${sourceParentDir}" if start && root.parent().is_some() => out.push_str(&root.parent().unwrap_or(root).to_string_lossy()),
            macro_ => return Err(format!("its build folder has {macro_}, which is not filled in here")),
        }
        rest = after;
    }
    Ok(out + rest)
}

/// For each configure preset, the first build preset of it that builds everything. One with targets of its own may do
/// anything, such as load the board. Worked out once: a long file of both kinds would take for ever otherwise.
fn ready<'a>(build: &Kind<'a>) -> HashMap<&'a str, &'a str> {
    let mut out = HashMap::new();
    for (i, b) in build.all.iter().enumerate().filter(|(_, b)| b.v["hidden"] != true && !build.twice.contains(b.name)) {
        let Ok(chain) = build.whole(i) else { continue };
        let Some(of) = field(&chain, "configurePreset").and_then(Value::as_str) else { continue };
        if field(&chain, "targets").is_none() && no_condition(&chain).is_ok() && plain(b.name, "name").is_ok() && !b.name.starts_with('-') {
            out.entry(of).or_insert(b.name);
        }
    }
    out
}

fn one(root: &Path, at: usize, configure: &Kind, ready: &HashMap<&str, &str>) -> Result<Preset, String> {
    let e = &configure.all[at];
    plain(e.name, "name")?;
    if configure.twice.contains(e.name) {
        return Err("it is written more than once".into());
    }
    let chain = configure.whole(at)?;
    no_condition(&chain)?;
    let folder = text_field(&chain, "binaryDir")?.map(|d| fill(d, e.name, root)).transpose()?;
    if let Some(f) = &folder {
        plain(f, "build folder")?;
    }
    let set = |key: &str| field(&chain, key).is_some() || chain.iter().find_map(|v| v["cacheVariables"].get(key)).is_some_and(|v| !v.is_null());
    let cross = ["toolchainFile", "CMAKE_TOOLCHAIN_FILE", "CMAKE_SYSTEM_NAME"].into_iter().any(set);
    let board = chain.iter().find_map(|v| cache(v, "BOARD").or_else(|| cache(v, "PICO_BOARD"))).map(String::from);
    Ok(Preset { name: e.name.to_string(), folder, build: ready.get(e.name).map(|n| (*n).to_string()), cross, board })
}

/// Reads the text of the files, in the order of [`FILES`]. Included files are named and not used.
fn parse(root: &Path, files: &[(&str, String)]) -> Result<Presets, String> {
    let mut read: Vec<(&str, Value)> = Vec::new();
    for (file, text) in files {
        read.push((*file, serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{file} cannot be read: {e}"))?));
    }
    let mut out = Presets::default();
    for (file, v) in &read {
        included(root, file, v, &mut out);
    }
    let (configure, build) = (Kind::new(&read, "configurePresets"), Kind::new(&read, "buildPresets"));
    out.any |= !configure.all.is_empty();
    let ready = ready(&build);
    let mut told = HashSet::new();
    for (at, e) in configure.all.iter().enumerate().filter(|(_, e)| e.v["hidden"] != true) {
        match one(root, at, &configure, &ready) {
            Ok(p) => out.list.push(p),
            // A name that is written twice is told once.
            Err(why) if told.insert(e.name) => out.left.push(format!("the preset {:?} is not read: {why}", e.name)),
            Err(_) => {}
        }
    }
    Ok(out)
}

/// Says which files a preset file includes, and which presets are in them. Only a file inside the project is opened.
fn included(root: &Path, file: &str, v: &Value, out: &mut Presets) {
    let Some(list) = v.get("include").filter(|v| !v.is_null()) else { return };
    out.any = true;
    out.left.push(format!("{file} includes more files: their presets are not listed"));
    for name in list.as_array().into_iter().flatten().filter_map(Value::as_str).take(MOST_NAMED) {
        let inside = !name.contains(['$', ':', '\\', '\0']) && Path::new(name).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        let text = if inside { io::read_text(&root.join(name)).ok().flatten() } else { None };
        let there: Option<Value> = text.and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok());
        let presets = there.as_ref().and_then(|v| v["configurePresets"].as_array()).into_iter().flatten().filter(|p| p["hidden"] != true).filter_map(|p| p["name"].as_str());
        for preset in presets.take(MOST_NAMED) {
            out.left.push(format!("the preset {preset:?} is not read: it is in {name}, which {file} includes"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_of(text: &str) -> Presets {
        parse(Path::new("/w/amp"), &[(FILES[0], text.to_string())]).unwrap()
    }

    fn folders(p: &Presets) -> Vec<(&str, Option<&str>)> {
        p.list.iter().map(|p| (p.name.as_str(), p.folder.as_deref())).collect()
    }

    #[test]
    fn the_first_base_wins_and_the_name_is_that_of_the_preset() {
        // b writes its folder first in the list of c, so c gets that one, and a's toolchain file.
        let p = read_of(r#"{"configurePresets":[
            {"name":"a","hidden":true,"binaryDir":"${sourceDir}/a/${presetName}","toolchainFile":"arm.cmake"},
            {"name":"b","hidden":true,"binaryDir":"${sourceDir}/b/${presetName}"},
            {"name":"c","inherits":["b","a"]},
            {"name":"d","inherits":"a","binaryDir":"out/d","toolchainFile":null}]}"#);
        assert_eq!(folders(&p), [("c", Some("./b/c")), ("d", Some("out/d"))]);
        assert_eq!(p.list.iter().map(|p| p.cross).collect::<Vec<_>>(), [true, false], "null takes the toolchain file away again");
        assert!(p.left.is_empty() && p.any);
        assert_eq!(p.list[0].path(Path::new("/w/amp")), Some(PathBuf::from("/w/amp/b/c")));
    }

    #[test]
    fn a_folder_beside_the_project_keeps_its_name() {
        let p = read_of(r#"{"configurePresets":[
            {"name":"x","binaryDir":"${sourceDir}-build/${presetName}"},
            {"name":"y","binaryDir":"${sourceParentDir}/out"},
            {"name":"z","binaryDir":"${sourceDir}"},
            {"name":"v","binaryDir":"cost$5/${presetName}"}]}"#);
        assert_eq!(folders(&p), [("x", Some("/w/amp-build/x")), ("y", Some("/w/out")), ("z", Some(".")), ("v", Some("cost$5/v"))]);
    }

    #[test]
    fn what_only_cmake_can_answer_is_not_read_and_says_why() {
        let p = read_of(r#"{"configurePresets":[
            {"name":"host","binaryDir":"${sourceDir}/${hostSystemName}"},
            {"name":"env","binaryDir":"$env{HOME}/b"},
            {"name":"late","binaryDir":"/b/${sourceDir}"},
            {"name":"win","binaryDir":"b","condition":{"type":"equals","lhs":"${hostSystemName}","rhs":"Windows"}},
            {"name":"ever","binaryDir":"b","condition":true},
            {"name":"base","hidden":true,"condition":false},
            {"name":"heir","inherits":"base","binaryDir":"b"},
            {"name":"lost","inherits":"nowhere"},
            {"name":"line\nbreak","binaryDir":"b"},
            {"name":"same"},{"name":"same"}]}"#);
        assert_eq!(folders(&p), [("ever", Some("b"))]);
        let why = |name: &str| p.left.iter().find(|l| l.starts_with(&format!("the preset {name:?}"))).cloned().unwrap_or_default();
        for (name, word) in [("host", "${hostSystemName}"), ("env", "$env{HOME}"), ("late", "${sourceDir}"), ("win", "condition"), ("heir", "condition"), ("lost", "nowhere"), ("line\nbreak", "line break"), ("same", "more than once")] {
            assert!(why(name).contains(word), "{name}: {:?}", p.left);
        }
        assert_eq!(p.left.len(), 8, "each is told once: {:?}", p.left);
    }

    #[test]
    fn a_loop_of_bases_ends() {
        let p = read_of(r#"{"configurePresets":[{"name":"a","inherits":"b"},{"name":"b","inherits":["a"]},{"name":"c","inherits":"c"}]}"#);
        assert!(p.list.is_empty() && p.any);
        assert_eq!(p.left.len(), 3);
        assert!(p.left.iter().all(|l| l.contains("inherits itself")), "{:?}", p.left);
        // A base that two bases share is no loop.
        let p = read_of(r#"{"configurePresets":[{"name":"r","hidden":true,"binaryDir":"o"},{"name":"x","hidden":true,"inherits":"r"},{"name":"y","hidden":true,"inherits":"r"},{"name":"z","inherits":["x","y"]}]}"#);
        assert_eq!(folders(&p), [("z", Some("o"))]);
        // A long line of bases ends too, and does not end the stack.
        let all: Vec<String> = (0..5000).map(|i| format!(r#"{{"name":"p{i}","inherits":"p{}"}}"#, i + 1)).collect();
        let p = read_of(&format!(r#"{{"configurePresets":[{}]}}"#, all.join(",")));
        assert!(p.list.is_empty() && p.left[0].contains("more than 64"), "{}", p.left[0]);
    }

    #[test]
    fn the_persons_own_file_inherits_from_the_projects_and_not_the_other_way_round() {
        let own = r#"{"configurePresets":[{"name":"Mine","inherits":"default"}]}"#.to_string();
        let project = r#"{"configurePresets":[{"name":"default","hidden":true,"binaryDir":"${sourceDir}/build/${presetName}"},{"name":"Wrong","inherits":"Mine"}]}"#.to_string();
        let p = parse(Path::new("/w/amp"), &[(FILES[0], project), (FILES[1], own)]).unwrap();
        assert_eq!(folders(&p), [("Mine", Some("./build/Mine"))]);
        assert!(p.left.len() == 1 && p.left[0].contains("\"Wrong\"") && p.left[0].contains("inherits Mine"), "{:?}", p.left);
    }

    #[test]
    fn the_build_preset_is_one_that_builds_everything() {
        let p = read_of(r#"{"configurePresets":[{"name":"Debug","binaryDir":"b"},{"name":"Release","binaryDir":"r"}],"buildPresets":[
            {"name":"load","configurePreset":"Debug","targets":["flash"]},
            {"name":"base","hidden":true,"configurePreset":"Debug"},
            {"name":"all of it","inherits":"base"},
            {"name":"-r","configurePreset":"Release"}]}"#);
        assert_eq!(p.list[0].build.as_deref(), Some("all of it"));
        assert_eq!(p.list[1].build, None, "a name that a tool would read as an option");
        assert_eq!(p.list[0].line(Os::Linux, &[]).unwrap(), "cmake --preset Debug && cmake --build --preset 'all of it'");
        assert_eq!(p.list[1].line(Os::Linux, &["--target", "amp"]).unwrap(), "cmake --preset Release && cmake --build r --target amp");
    }

    #[test]
    fn a_name_or_a_folder_that_is_too_long_is_not_read() {
        let long = "x".repeat(4097);
        let p = read_of(&format!(r#"{{"configurePresets":[{{"name":"{long}","binaryDir":"b"}},{{"name":"f","binaryDir":"{long}"}}]}}"#));
        assert!(p.list.is_empty() && p.any);
        assert_eq!(p.left.len(), 2);
        assert!(p.left.iter().all(|l| l.ends_with("is longer than 4096 bytes")));
    }

    #[test]
    fn a_file_that_is_not_json_is_an_error_and_odd_values_are_not() {
        assert!(parse(Path::new("/w"), &[(FILES[0], "{".into())]).unwrap_err().starts_with("CMakePresets.json cannot be read: "));
        for text in ["{}", "[]", "null", "5", r#"{"configurePresets":5}"#, r#"{"configurePresets":[5,null,{"name":5}]}"#] {
            assert_eq!(read_of(text), Presets::default(), "{text}");
        }
        let p = read_of(r#"{"configurePresets":[{"name":"n","binaryDir":7}]}"#);
        assert!(p.left[0].contains("binaryDir is not a text"), "{:?}", p.left);
    }
}

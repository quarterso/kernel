//! The build of a CMake project with presets, as STM32CubeMX writes one: which preset was chosen, where its ELF is, and
//! whether that ELF still fits the sources.
//!
//! The choice is kept for each project in Kernel's settings folder. With more than one preset and no choice, nothing is
//! taken: the preset that was built last is only a suggestion. An ELF is looked for in the folder of the chosen preset, never
//! in the whole project, and two of them are a question too.
//!
//! Nothing here runs CMake, and nothing is written into the project or into a build folder.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use quarter_compat::presets::{self, Preset, Presets};
use quarter_engine::{place, reach};
use serde::{Deserialize, Serialize};

/// The file in Kernel's settings folder.
pub const FILE: &str = "cmake-presets.json";

/// What the times of the files say when nothing is newer than the build.
pub const COMPARED: &str = "Compared by the time of the files: no source or header of the project is newer than this build.";

/// More files than this are not looked through.
const MOST_FILES: usize = 200_000;
/// How deep below the folder of a preset an ELF is looked for.
const DEEPEST: usize = 8;
/// A larger compile_commands.json is not read.
const LARGEST_DATABASE: u64 = 64 << 20;
/// The compiler writes the call graph, and then the assembler writes the object file. An object file that is newer by more than
/// this is of a later run.
const ASSEMBLED: Duration = Duration::from_secs(10);

/// What was chosen for one project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    preset: Option<String>,
    /// For a preset whose folder has more than one ELF: the one that counts, from that folder.
    #[serde(default)]
    elf: BTreeMap<String, String>,
}

/// What the window shows of a project with presets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Look {
    pub presets: Vec<Preset>,
    /// What was not read, and why, each without a full stop.
    pub left: Vec<String>,
    /// The name of the chosen preset. None is a question.
    pub chosen: Option<String>,
    /// The name of the preset whose program is the newest one: a suggestion and no choice.
    pub last: Option<String>,
    pub elf: Option<PathBuf>,
    /// The ELF files to choose from, from the folder of the preset. Empty when there is nothing to ask.
    pub elves: Vec<String>,
    /// Why there is no ELF, as a sentence.
    pub why: Option<String>,
    /// The build folder of the chosen preset, whose compile_commands.json counts for the editor, once it is there.
    pub database: Option<PathBuf>,
}

fn store() -> Option<PathBuf> {
    crate::run_task::window_settings().map(|d| d.join(FILE))
}

fn all(store: &Path) -> Result<BTreeMap<String, Kept>, String> {
    match std::fs::read_to_string(store) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{} cannot be read: {e}", store.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{}: {e}", store.display())),
    }
}

/// What was chosen for this project. A file that cannot be read counts as no choice, so the person is asked.
fn kept(store: Option<&Path>, root: &Path) -> Kept {
    let read = || all(store?).ok()?.remove(&crate::trust::key(root)?);
    read().unwrap_or_default()
}

/// Changes what is kept for a project. The file is made beside itself and put in place whole.
fn keep(store: &Path, root: &Path, change: impl FnOnce(&mut Kept)) -> Result<(), String> {
    let key = crate::trust::key(root).ok_or_else(|| format!("{} is not a folder", root.display()))?;
    let mut all = all(store)?;
    change(all.entry(key).or_default());
    let part = store.with_extension(format!("{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(store.parent().unwrap_or(Path::new("."))).and_then(|()| std::fs::write(&part, text)).and_then(|()| std::fs::rename(&part, store)).map_err(|e| format!("{}: {e}", store.display()))
}

/// Chooses a preset for the project, by its name.
pub fn choose(root: &Path, preset: &str) -> Result<(), String> {
    choose_in(&store().ok_or("Kernel's settings folder cannot be found")?, root, preset)
}

pub fn choose_in(store: &Path, root: &Path, preset: &str) -> Result<(), String> {
    keep(store, root, |k| k.preset = Some(preset.to_string()))
}

/// Chooses which ELF of a preset counts, by its path from the folder of the preset.
pub fn choose_elf(root: &Path, preset: &str, elf: &str) -> Result<(), String> {
    choose_elf_in(&store().ok_or("Kernel's settings folder cannot be found")?, root, preset, elf)
}

pub fn choose_elf_in(store: &Path, root: &Path, preset: &str, elf: &str) -> Result<(), String> {
    keep(store, root, |k| {
        k.elf.insert(preset.to_string(), elf.to_string());
    })
}

/// The name of the chosen preset. The only one there is needs no question, unless there are more that were not read.
fn chosen(read: &Presets, kept: &Kept) -> Option<String> {
    let there = |n: &String| read.list.iter().any(|p| p.name == *n);
    if let Some(name) = kept.preset.clone().filter(there) {
        return Some(name);
    }
    match &read.list[..] {
        [one] if read.left.is_empty() => Some(one.name.clone()),
        _ => None,
    }
}

/// The build folder of a preset, with the links on the way followed when it is there. None when the preset names none, or one
/// on a different computer.
fn folder(root: &Path, p: &Preset) -> Option<PathBuf> {
    reach::near(root, p.folder.as_deref()?)?;
    let at = p.path(root)?;
    Some(match reach::through_links(root, &at) {
        Ok(to) => to?,
        Err(_) => at,
    })
}

fn real(root: &Path) -> PathBuf {
    place::real(root).unwrap_or_else(|_| root.to_path_buf())
}

/// Whether a file is a program for an ARM or a RISC-V chip.
fn is_firmware(path: &Path) -> bool {
    matches!(machine(path), Some(40 | 243))
}

/// The number of the processor that a program is for. None for what is not an ELF that is linked, such as an object file or a
/// library.
fn machine(path: &Path) -> Option<u16> {
    let mut head = [0u8; 20];
    if std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_err() || !head.starts_with(b"\x7fELF") {
        return None;
    }
    let two = |i: usize| if head[5] == 2 { u16::from_be_bytes([head[i], head[i + 1]]) } else { u16::from_le_bytes([head[i], head[i + 1]]) };
    // 2 is a program. 3 is one that can be loaded anywhere, and also a shared library.
    let linked = two(16) == 2 || (two(16) == 3 && !path.to_string_lossy().contains(".so"));
    linked.then(|| two(18))
}

/// The programs for a chip in the folder of a preset, sorted. `_deps` has the tests of what CMake fetched, and `CMakeFiles` the
/// programs with which CMake tries the compiler. The folders of the `others` presets are theirs.
fn firmware(folder: &Path, others: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    programs(folder, others, is_firmware)
}

/// The files there that are `wanted`, without those that no linker makes.
fn programs(folder: &Path, others: &[PathBuf], wanted: impl Fn(&Path) -> bool) -> Result<Vec<PathBuf>, String> {
    let mut out = vec![];
    let mut todo = vec![(folder.to_path_buf(), 0)];
    let mut looked = 0;
    while let Some((dir, deep)) = todo.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            looked += 1;
            if looked > MOST_FILES {
                return Err(format!("The folder {} has more than {MOST_FILES} files, so no program was looked for.", folder.display()));
            }
            let (path, name) = (e.path(), e.file_name().to_string_lossy().into_owned());
            // A link is not followed: what it leads to is not a part of this build.
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if deep < DEEPEST && !name.starts_with('.') && name != "_deps" && name != "CMakeFiles" && !others.contains(&path) {
                    todo.push((path, deep + 1));
                }
            } else if kind.is_file() && !not_a_program(&name) && wanted(&path) {
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Endings that no linker gives a program, so that these files need not be opened.
fn not_a_program(name: &str) -> bool {
    let end = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["o", "obj", "a", "d", "su", "map", "bin", "hex", "txt", "json", "cmake", "ninja", "c", "h", "s"].contains(&end.as_str())
}

fn changed(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// The preset that was built last, by the time of its newest program. None when two presets share that folder.
fn last_built(folders: &[(String, PathBuf)]) -> Option<String> {
    let all: Vec<PathBuf> = folders.iter().map(|f| f.1.clone()).collect();
    let newest = folders.iter().filter(|f| all.iter().filter(|d| **d == f.1).count() == 1).filter_map(|(name, dir)| {
        let at = firmware(dir, &all).ok()?.iter().filter_map(|p| changed(p)).max()?;
        Some((at, name))
    });
    newest.max().map(|(_, name)| name.clone())
}

/// What there is to show of the project in `root`. None when it has no CMake presets, and when a different tool builds it.
pub fn look(root: &Path) -> Option<Look> {
    look_in(store().as_deref(), root)
}

pub fn look_in(store: Option<&Path>, root: &Path) -> Option<Look> {
    let read = match presets::of(root)? {
        Ok(read) => read,
        Err(e) => return Some(Look { why: Some(format!("{e}.")), ..Look::default() }),
    };
    let kept = kept(store, root);
    let root = &real(root);
    let folders: Vec<(String, PathBuf)> = read.list.iter().filter_map(|p| Some((p.name.clone(), folder(root, p)?))).collect();
    let mut look = Look { chosen: chosen(&read, &kept), last: last_built(&folders), presets: read.list, left: read.left, ..Look::default() };
    if look.presets.is_empty() {
        look.why = Some("Kernel can read none of the CMake presets, so it does not build this project.".into());
        return Some(look);
    }
    let Some(name) = look.chosen.clone() else {
        look.why = Some("This project has more than one CMake preset. Choose the one to build. Kernel keeps the choice for this project.".into());
        return Some(look);
    };
    let Some(dir) = folders.iter().find(|f| f.0 == name).map(|f| f.1.clone()) else {
        look.why = Some(format!("The preset {name} has no build folder that Kernel can read, so its size and its gate cannot be shown."));
        return Some(look);
    };
    look.database = Some(dir.clone());
    let others: Vec<PathBuf> = folders.iter().filter(|f| f.1 != dir).map(|f| f.1.clone()).collect();
    match firmware(&dir, &others) {
        Err(e) => look.why = Some(e),
        Ok(found) => match &found[..] {
            [] => {
                // Without a toolchain it may well be built, as a program for this computer. Then "not built" would be wrong.
                let none = format!("there is no program for an ARM or RISC-V chip in {}", shown(root, &dir));
                let cross = look.presets.iter().any(|p| p.name == name && p.cross);
                look.why = Some(if cross { format!("The preset {name} is not built: {none}. Build once.") } else { format!("The preset {name} has no size to show: {none}. If it is for a chip, build once.") });
            }
            [one] => look.elf = Some(one.clone()),
            many => {
                let names: Vec<String> = many.iter().map(|p| shown(&dir, p)).collect();
                look.elf = kept.elf.get(&name).and_then(|k| names.iter().position(|n| n == k)).map(|i| many[i].clone());
                if look.elf.is_none() {
                    look.why = Some(format!("The preset {name} has built {} programs. Choose the one whose size and gate count.", names.len()));
                }
                look.elves = names;
            }
        },
    }
    Some(look)
}

fn shown(root: &Path, path: &Path) -> String {
    place::below(root, path).filter(|p| !p.is_empty()).unwrap_or_else(|| path.display().to_string())
}

/// What the presets of a project say of a build that is checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fit {
    /// Why it may not be the build that is wanted, as a sentence: it is of a different preset than the chosen one, or a source
    /// is newer or gone. Everything that is checked on it is then Not checked.
    pub doubt: Option<String>,
    /// What is not known of it, as a sentence, such as its preset. It is said with the answer and changes none.
    pub open: Option<String>,
}

impl Fit {
    fn of(said: Result<Option<String>, String>) -> Fit {
        match said {
            Ok(open) => Fit { doubt: None, open },
            Err(why) => Fit { doubt: Some(why), open: None },
        }
    }
}

/// Why an ELF may not be the build that is wanted, as a sentence. None when nothing speaks against it, and for a project
/// without CMake presets.
pub fn doubt(root: &Path, elf: &Path) -> Option<String> {
    doubt_in(store().as_deref(), root, elf)
}

pub fn doubt_in(store: Option<&Path>, root: &Path, elf: &Path) -> Option<String> {
    fit_in(store, root, elf).doubt
}

pub fn fit_in(store: Option<&Path>, root: &Path, elf: &Path) -> Fit {
    match Builds::read(store, root) {
        None => Fit::default(),
        Some(Err(why)) => Fit::of(Err(why)),
        Some(Ok(b)) => Fit::of(place::real(elf).map_err(|_| format!("{} cannot be read.", elf.display())).and_then(|elf| b.judge(&elf))),
    }
}

/// The folder of a file with rules, and the current folder: where [`fit_of`] and [`fit_of_calls`] look for the project of a
/// build that is in none itself.
pub fn places(rules: &str) -> Vec<PathBuf> {
    let beside = Path::new(rules).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    place::real(beside).ok().into_iter().chain(std::env::current_dir().ok()).collect()
}

/// The same for an ELF that is named on the command line. Its project is the first folder with presets above it. When there is
/// none, it is one of `folders`, but only when the ELF is a build of that project: in one of its build folders, or a copy of
/// an ELF there.
pub fn fit_of(elf: &Path, folders: &[PathBuf]) -> Fit {
    fit_of_in(store().as_deref(), elf, folders)
}

pub fn fit_of_in(store: Option<&Path>, elf: &Path, folders: &[PathBuf]) -> Fit {
    let Ok(elf) = place::real(elf) else { return Fit::default() };
    if let Some(root) = elf.ancestors().skip(1).find(|d| presets::of(d).is_some()) {
        return fit_in(store, root, &elf);
    }
    let mut open = None;
    for (i, dir) in folders.iter().enumerate() {
        if folders[..i].contains(dir) {
            continue;
        }
        let b = match Builds::read(store, dir) {
            None => continue,
            Some(Err(why)) => return Fit::of(Err(why)),
            Some(Ok(b)) => b,
        };
        if b.made(&elf) {
            return Fit::of(b.judge(&elf));
        }
        match b.twins(&elf) {
            Err(why) => return Fit::of(Err(why)),
            Ok(twins) if !twins.is_empty() => return Fit::of(b.as_twin(&elf, &twins)),
            Ok(_) => open = open.or_else(|| Some(b.outside(&elf))),
        }
    }
    Fit { doubt: None, open }
}

/// The same for the call graph that was read from `files`, the `.ci` files in the folder `ci`. The compiler writes one of them
/// only when its source is compiled, so one that is older than the program says little. What counts is the program that was
/// built with them, and that none of them is left from an earlier build. That is asked in every project.
pub fn fit_of_calls(ci: &Path, files: &[PathBuf], folders: &[PathBuf]) -> Fit {
    fit_of_calls_in(store().as_deref(), ci, files, folders)
}

pub fn fit_of_calls_in(store: Option<&Path>, ci: &Path, files: &[PathBuf], folders: &[PathBuf]) -> Fit {
    let Ok(dir) = place::real(ci) else { return Fit::default() };
    let files: Vec<PathBuf> = files.iter().map(|f| f.strip_prefix(ci).map_or_else(|_| f.clone(), |rest| dir.join(rest))).collect();
    let above = dir.ancestors().find(|d| presets::of(d).is_some()).map(Path::to_path_buf);
    let inside = above.is_some();
    let mut open = None;
    for root in above.into_iter().chain(folders.iter().filter(|_| !inside).cloned()) {
        match Builds::read(store, &root) {
            None => {}
            Some(Err(why)) => return Fit::of(Err(why)),
            Some(Ok(b)) if inside || one_of_each_folder(&files).iter().any(|f| b.made(f)) => return Fit::of(b.judge_calls(&files)),
            Some(Ok(b)) => open = open.or_else(|| Some(b.outside(&dir))),
        }
    }
    let places: Vec<PathBuf> = folders.iter().map(|f| real(f)).collect();
    Fit::of(current(&dir, &files, None, &places, false).map(|()| open))
}

/// What the times say of one call graph file.
struct Call {
    at: SystemTime,
    /// The object file beside it.
    object: Option<SystemTime>,
    source: Option<(SystemTime, PathBuf)>,
}

impl Call {
    /// None when its own time cannot be read.
    fn of(root: &Path, file: &Path, built_in: Option<&Path>, places: &[PathBuf]) -> Option<Call> {
        let time = |p: &Path| {
            let to = reach::through_links(root, p).ok()?.filter(|to| to.is_file())?;
            Some((changed(&to)?, to))
        };
        let object = ["o", "obj"].iter().filter_map(|end| time(&file.with_extension(end))).map(|o| o.0).max();
        Some(Call { at: changed(file)?, object, source: source_of(file, built_in, places).iter().find_map(|s| time(s)) })
    }

    /// Whether the source is newer.
    fn older(&self) -> bool {
        self.source.as_ref().is_some_and(|s| s.0 > self.at)
    }

    /// Whether the object file is of a later run of the compiler, which wrote no call graph. A source that was changed between
    /// the two leaves no doubt. Without one, only the time that the assembler needs is allowed for.
    fn left(&self) -> bool {
        let Some(object) = self.object else { return false };
        object > self.at + ASSEMBLED || (self.older() && self.source.as_ref().is_some_and(|s| s.0 <= object))
    }
}

/// Where the source of a `.ci` file may be, the likeliest place first. The compiler wrote its name in the title of the graph, as
/// it was given, and not the folder that it ran in. CMake runs it in the build folder. Without one it ran in a folder above the
/// file: STM32CubeMX writes a Makefile that makes `build/main.ci` of `Core/Src/main.c`, and STM32CubeIDE makes
/// `Debug/Core/Src/main.ci` of `../Core/Src/main.c`. When the build folder is not in the project, it ran in one of `places`.
fn source_of(file: &Path, built_in: Option<&Path>, places: &[PathBuf]) -> Vec<PathBuf> {
    let title = || {
        let mut head = vec![];
        std::fs::File::open(file).ok()?.take(8 << 10).read_to_end(&mut head).ok()?;
        let head = String::from_utf8_lossy(&head).into_owned();
        crate::stack_budget::quoted(head.lines().next()?, "title")
    };
    let Some(title) = title() else { return vec![] };
    let from: Vec<&Path> = match built_in {
        Some(dir) => vec![dir],
        None => file.ancestors().skip(1).chain(places.iter().map(PathBuf::as_path)).collect(),
    };
    from.into_iter().filter_map(|dir| reach::near(dir, &title)).collect()
}

/// Whether there is a program that these call graph files can be of: in their folder `dir`, or in the one of `places` that has
/// it. A folder with too many files to look through counts as one with a program.
fn linked(dir: &Path, files: &[PathBuf], places: &[PathBuf]) -> bool {
    // A folder such as .pio is not looked through from above, so it is asked by its name, also when `dir` is in it.
    let inner: BTreeSet<PathBuf> = files.iter().filter_map(|f| Some(dir.join(f.strip_prefix(dir).ok()?.components().next()?))).collect();
    let mut look: Vec<PathBuf> = [dir.to_path_buf()].into_iter().chain(inner).collect();
    for place in places.iter().filter(|p| p.as_path() != dir && dir.starts_with(p)) {
        let on_the_way = dir.ancestors().take_while(|d| *d != place.as_path());
        look.extend(on_the_way.filter(|d| d.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).map(Path::to_path_buf));
        look.push(place.clone());
    }
    look.iter().any(|d| !matches!(programs(d, &[], |p| machine(p).is_some()), Ok(found) if found.is_empty()))
}

/// Whether the target that a file was compiled for is not in the build any more. CMake lists the folders of those that are, and
/// leaves the files of the others where they are.
fn removed_target(targets: &str, built_in: &Path, file: &Path) -> bool {
    let own = file.ancestors().find(|d| d.extension().is_some_and(|e| e == "dir") && d.parent().is_some_and(|p| p.ends_with("CMakeFiles")));
    let Some(own) = own.and_then(|d| d.strip_prefix(built_in).ok()) else { return false };
    !targets.lines().any(|l| Path::new(l.trim()).ends_with(own))
}

/// Whether none of the call graph files is left from an earlier build. An error is a doubt, as a sentence. An ordinary build
/// that compiles only some sources leaves the other files old, so each is compared with its own object file and its own source,
/// and not with the program. `compared`: the program is newer than every source. Then a source that is newer than its call graph
/// was compiled without one, or its program was not built. Without that, a newer source counts when a different one is not newer
/// than its call graph: it was changed since the build. When every source is newer, they were changed, or they were checked out
/// after a build was unpacked. The times do not say which, so with a program there it is a doubt too. Without a program these
/// are call graphs that somebody kept, and nothing is said.
fn current(root: &Path, files: &[PathBuf], built_in: Option<&Path>, places: &[PathBuf], compared: bool) -> Result<(), String> {
    let mut all: Vec<(&Path, Call)> = vec![];
    for f in files {
        let call = Call::of(root, f, built_in, places).ok_or_else(|| format!("The time of {} cannot be read, so it cannot be compared with its source.", shown(root, f)))?;
        all.push((f.as_path(), call));
    }
    all.sort_by(|a, b| a.0.cmp(b.0));
    let some_as_before = all.iter().any(|(_, c)| c.source.is_some() && !c.older());
    let counts = compared || some_as_before || (all.iter().any(|(_, c)| c.older()) && linked(root, files, places));
    let old = |c: &Call| c.left() || (counts && c.older());
    let targets = built_in.and_then(|d| Some((d, std::fs::read_to_string(d.join("CMakeFiles/TargetDirectories.txt")).ok()?)));
    // The files of a removed target stay for good. They do no harm when a target that is there has compiled the same source.
    let replaced = |f: &Path, c: &Call| {
        let same = |other: &Call| !old(other) && matches!((&other.source, &c.source), (Some(a), Some(b)) if a.1 == b.1);
        targets.as_ref().is_some_and(|(d, t)| removed_target(t, d, f)) && all.iter().any(|(_, other)| same(other))
    };
    let Some((file, call)) = all.iter().find(|(f, c)| old(c) && !replaced(f, c)) else { return Ok(()) };
    let than = match &call.source {
        Some((_, s)) if call.older() => format!("its source {}", shown(root, s)),
        _ => "the object file beside it".to_string(),
    };
    let so = if compared || some_as_before || call.left() { "this part of the call graph is of an earlier build" } else { "it cannot be determined whether the call graph is of the sources that are there now" };
    let file = shown(root, file);
    Err(format!("The file {file} is older than {than}, so {so}. Build every program again with -fcallgraph-info=su. When that leaves {file} as it is, delete all .ci files and object files there and build once more."))
}

/// One file for each folder that has some: what is asked of a folder is asked once.
fn one_of_each_folder(files: &[PathBuf]) -> Vec<&PathBuf> {
    files.iter().map(|f| (f.parent(), f)).collect::<BTreeMap<_, _>>().into_values().collect()
}

/// The presets of a project, as they count for a build that is checked. In what follows an error is a doubt, as a sentence, and
/// the sentence of an `Ok` is what is not known and changes no answer.
struct Builds {
    root: PathBuf,
    /// The presets by name, with the build folder of each.
    folders: Vec<(String, PathBuf)>,
    /// The chosen preset.
    want: Option<String>,
    /// The chosen program of a preset, from its folder.
    elf: BTreeMap<String, String>,
}

impl Builds {
    /// None for a project without CMake presets.
    fn read(store: Option<&Path>, root: &Path) -> Option<Result<Builds, String>> {
        let read = match presets::of(root)? {
            Ok(read) => read,
            Err(e) => return Some(Err(format!("{e}, so the preset of this build cannot be determined."))),
        };
        // Choices that are there and cannot be read may name a different preset than the one of this ELF.
        if let Some(Err(e)) = store.map(all) {
            return Some(Err(format!("{e}, so the chosen preset cannot be determined.")));
        }
        let kept = kept(store, root);
        let want = chosen(&read, &kept);
        let root = real(root);
        let folders = read.list.iter().filter_map(|p| Some((p.name.clone(), folder(&root, p)?))).collect();
        Some(Ok(Builds { root, folders, want, elf: kept.elf }))
    }

    /// The presets whose folder a file is in. One folder can be in the other: the nearest one made the file.
    fn of(&self, file: &Path) -> Vec<&(String, PathBuf)> {
        let nearest = self.folders.iter().filter(|f| file.starts_with(&f.1)).map(|f| f.1.components().count()).max();
        self.folders.iter().filter(|f| file.starts_with(&f.1) && Some(f.1.components().count()) == nearest).collect()
    }

    fn others(&self, dir: &Path) -> Vec<PathBuf> {
        self.folders.iter().filter(|f| f.1.as_path() != dir).map(|f| f.1.clone()).collect()
    }

    /// The build folder of CMake that a file is in, when it is the folder of no preset that was read.
    fn unnamed<'a>(&self, file: &'a Path) -> Option<&'a Path> {
        file.ancestors().skip(1).take_while(|d| *d != self.root.as_path()).find(|d| d.join("CMakeCache.txt").is_file())
    }

    /// Whether a file that is not below the project is a part of its builds: in the folder of a preset, or in a build folder
    /// whose cache names this project as the sources.
    fn made(&self, file: &Path) -> bool {
        let home = |dir: &Path| {
            let cache = std::fs::read(dir.join("CMakeCache.txt")).ok()?;
            let cache = String::from_utf8_lossy(&cache).into_owned();
            let named = cache.lines().find_map(|l| l.strip_prefix("CMAKE_HOME_DIRECTORY:INTERNAL="))?;
            place::real(reach::near(&self.root, named)?).ok()
        };
        !self.of(file).is_empty() || self.unnamed(file).and_then(home).is_some_and(|h| h == self.root)
    }

    /// The preset that a file is a build of, by its folder. None when it is in the folder of none.
    fn preset(&self, file: &Path) -> Result<Option<&(String, PathBuf)>, String> {
        let of = self.of(file);
        match (&of[..], &self.want) {
            ([a, b, ..], _) => Err(format!("The presets {} and {} build in the same folder, so the preset of this build cannot be determined. Give each preset its own folder, with ${{presetName}} in its binaryDir.", a.0, b.0)),
            ([one], Some(want)) if one.0 != *want => Err(format!("This is a build of the preset {}, and {want} is the chosen one. Build {want}, or choose {} in the Kernel window.", one.0, one.0)),
            ([one], _) => Ok(Some(*one)),
            // A build folder that no preset which was read names, such as the one of a preset with a condition or of a plain
            // `cmake -B`, is not the build of the chosen preset either.
            ([], Some(want)) if self.folders.iter().any(|f| f.0 == *want) => match self.unnamed(file) {
                Some(dir) => Err(format!("{} is a build folder, and not the folder of {want}, the chosen preset. Build {want} and check its ELF.", shown(&self.root, dir))),
                None => Ok(None),
            },
            ([], _) => Ok(None),
        }
    }

    fn judge(&self, elf: &Path) -> Result<Option<String>, String> {
        let of = self.preset(elf)?;
        let loose = of.is_none() && self.unnamed(elf).is_none();
        if loose {
            let twins = self.twins(elf)?;
            if !twins.is_empty() {
                return self.as_twin(elf, &twins);
            }
        }
        self.fresh(elf, of.map(|f| f.1.as_path()).or_else(|| self.unnamed(elf)))?;
        let same = if loose { ", and no program there has the same bytes" } else { "" };
        Ok(of.is_none().then(|| format!("The preset of {} is not known: it is not in the build folder of a preset{same}. It was compared with the sources by the time of the files.", shown(&self.root, elf))))
    }

    /// The programs in the build folders of the presets that have the same bytes as this one, those of the chosen preset first.
    /// A copy has a new time and a new place, but it is still that build.
    fn twins(&self, elf: &Path) -> Result<Vec<PathBuf>, String> {
        let bad = |p: &Path, e: std::io::Error| format!("{} cannot be read, so the preset of this ELF cannot be determined: {e}.", shown(&self.root, p));
        let size = std::fs::metadata(elf).map_err(|e| bad(elf, e))?.len();
        let mut folders: Vec<&(String, PathBuf)> = self.folders.iter().collect();
        folders.sort_by_key(|f| Some(&f.0) != self.want.as_ref());
        let mut same_size = vec![];
        for f in folders {
            for p in programs(&f.1, &self.others(&f.1), |p| std::fs::metadata(p).is_ok_and(|m| m.len() == size))? {
                if !same_size.contains(&p) {
                    same_size.push(p);
                }
            }
        }
        if same_size.is_empty() {
            return Ok(vec![]);
        }
        let bytes = std::fs::read(elf).map_err(|e| bad(elf, e))?;
        let mut out = vec![];
        for p in same_size {
            if std::fs::read(&p).map_err(|e| bad(&p, e))? == bytes {
                out.push(p);
            }
        }
        Ok(out)
    }

    /// A copy is what its original is. With more than one original, one without a doubt is enough: the bytes are the same.
    fn as_twin(&self, elf: &Path, twins: &[PathBuf]) -> Result<Option<String>, String> {
        let mut first = None;
        for twin in twins {
            match self.judge(twin) {
                Ok(_) => return Ok(None),
                Err(why) => first = first.or_else(|| Some(format!("{} has the same bytes as {}. {why}", shown(&self.root, elf), shown(&self.root, twin)))),
            }
        }
        first.map_or(Ok(None), Err)
    }

    /// Whether a build is newer than what it is made of. `built_in` is its build folder, whose database lists sources too. A
    /// preset need not name it.
    fn fresh(&self, elf: &Path, built_in: Option<&Path>) -> Result<(), String> {
        let root = self.root.as_path();
        let name = shown(root, elf);
        let Some(built) = changed(elf) else { return Err(format!("The time of {name} cannot be read, so it cannot be compared with the sources.")) };
        // A folder that the project itself is in is no build folder to leave out.
        let mut skip: Vec<PathBuf> = self.folders.iter().map(|f| f.1.clone()).filter(|d| !root.starts_with(d)).collect();
        // The folder of this build is one too, also when no preset names it. With a CMakeLists.txt it has sources of its own.
        skip.extend(built_in.filter(|d| !root.starts_with(d) && !d.join("CMakeLists.txt").is_file()).map(Path::to_path_buf));
        let seen = sources(root, &skip, built_in).map_err(|why| format!("{why}, so the build cannot be compared with every source."))?;
        if let Some((_, file)) = seen.newest.filter(|n| n.0 > built) {
            return Err(format!("{file} is newer than {name}, by the time of the files. Build again. When that leaves {name} as it is, delete it and build once more."));
        }
        if let Some(file) = seen.gone {
            return Err(format!("{file} no longer exists, and the compile_commands.json of this build lists it. Configure and build again."));
        }
        if let Some(file) = built_in.and_then(|d| self.unlisted(elf, built, d, &skip)) {
            return Err(format!("{file} no longer exists, and the debug information of {name} names it. CMake was run after this build. Build again. When that leaves {name} as it is, delete it and build once more."));
        }
        Ok(())
    }

    /// A source of the program that is not there, when CMake wrote its build files after the program was linked. Such files do
    /// not list the source any more, as with `file(GLOB)`, so only the program itself still names it. One that was compiled in a
    /// different folder is of a library that came as it is. None when the program has no debug information.
    fn unlisted(&self, elf: &Path, built: SystemTime, built_in: &Path, skip: &[PathBuf]) -> Option<String> {
        let root = self.root.as_path();
        if !["build.ninja", "Makefile", "compile_commands.json"].iter().any(|f| changed(&built_in.join(f)).is_some_and(|at| at > built)) {
            return None;
        }
        let missing = |(from, file): (String, String)| {
            let dir = reach::near(built_in, &from)?;
            let from = if matches!(reach::through_links(root, &dir), Ok(Some(d)) if d.starts_with(built_in)) {
                dir
            } else {
                let top = shortened(built_in, &from)?;
                // The name was shortened in the same way, unless it was given from the build folder.
                let given = file.starts_with("..") || reach::through_links(root, &reach::near(built_in, &file)?).is_ok();
                let at = if given { built_in } else { top };
                at.to_path_buf()
            };
            let file = reach::near(&from, &file)?;
            let e = reach::through_links(root, &file).err()?;
            if !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) {
                return None;
            }
            let at = place_of_gone(root, &file);
            (at.starts_with(root) && !skip.iter().any(|d| at.starts_with(d))).then(|| shown(root, &at))
        };
        crate::debug_info::sources(elf).ok()?.into_iter().filter_map(missing).min()
    }

    fn judge_calls(&self, files: &[PathBuf]) -> Result<Option<String>, String> {
        let mut dirs: BTreeMap<&Path, &Path> = BTreeMap::new();
        for f in files {
            if let Some(of) = self.of(f).first() {
                dirs.entry(of.1.as_path()).or_insert(f.as_path());
            }
        }
        let mut dirs = dirs.into_iter();
        let (first, second) = (dirs.next(), dirs.next());
        if let (Some(a), Some(b)) = (first, second) {
            return Err(format!("The call graph has files of more than one preset, from {} and from {}. Name the build folder of one preset with --ci.", shown(&self.root, a.0), shown(&self.root, b.0)));
        }
        // Without a preset folder, a build folder that no preset names counts the same way: by its program.
        let first = first.or_else(|| files.iter().find_map(|f| Some((self.unnamed(f)?, f.as_path()))));
        let Some((dir, file)) = first else { return self.judge_loose_calls(files) };
        let preset = self.preset(file)?;
        let mut built = firmware(dir, &self.others(dir))?;
        if built.is_empty() {
            // A chip of a different kind, such as an AVR, or a program for this computer.
            built = programs(dir, &self.others(dir), |p| machine(p).is_some())?;
        }
        let one = preset.and_then(|p| self.elf.get(&p.0)).and_then(|k| built.iter().find(|p| shown(dir, p) == *k));
        let built = one.map_or(&built[..], std::slice::from_ref);
        if built.is_empty() {
            return Err(format!("There is no ELF of a finished build in {}, so it is not known whether the call graph is of a build that ended. Build once.", shown(&self.root, dir)));
        }
        for elf in built {
            self.fresh(elf, Some(dir))?;
        }
        current(&self.root, files, Some(dir), &[], true)?;
        Ok(preset.is_none().then(|| "The preset of this call graph is not known: it is not in the build folder of a preset. It was compared with the sources by the time of the files.".into()))
    }

    /// Call graphs outside the build folder of every preset, such as kept ones: the time of the newest is all there is.
    fn judge_loose_calls(&self, files: &[PathBuf]) -> Result<Option<String>, String> {
        for f in one_of_each_folder(files) {
            self.preset(f)?;
        }
        let Some(newest) = files.iter().max_by_key(|f| changed(f)) else { return Ok(None) };
        self.fresh(newest, None)?;
        current(&self.root, files, None, std::slice::from_ref(&self.root), true)?;
        Ok(Some("The preset of this call graph is not known: it is not in the build folder of a preset. It was compared with the sources by the time of the files.".into()))
    }

    fn outside(&self, what: &Path) -> String {
        format!("{} is outside the project in {} and is not one of the builds there. It was not compared with the presets and the sources of that project, so it can be an older build.", what.display(), self.root.display())
    }
}

/// What a build is made of, by its name: sources, headers and the files that they include, linker scripts, libraries that are
/// linked in, templates that are filled in, and what CMake reads.
fn is_source(name: &str) -> bool {
    let end = Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let ends = ["c", "h", "cc", "cpp", "cxx", "c++", "hh", "hpp", "hxx", "ipp", "tpp", "tcc", "inl", "inc", "def", "in", "a", "x", "s", "asm", "ld", "lds", "icf", "sct", "cmake"];
    ends.contains(&end.as_str()) || name == "CMakeLists.txt" || presets::FILES.contains(&name)
}

/// What the sources of a build are now.
struct Sources {
    /// The newest one, and its time.
    newest: Option<(SystemTime, String)>,
    /// One that the database of the build lists and that is not there any more.
    gone: Option<String>,
}

/// The sources of the project: the files below `root`, without the build folders in `skip`, and the files that the database in
/// `built_in` lists. An error, without a full stop, when a part of them cannot be looked at.
fn sources(root: &Path, skip: &[PathBuf], built_in: Option<&Path>) -> Result<Sources, String> {
    let mut newest: Option<(SystemTime, String)> = None;
    let mut take = |path: &Path| -> Result<(), String> {
        let at = std::fs::metadata(path).and_then(|m| m.modified()).map_err(|e| format!("The time of {} cannot be read: {e}", shown(root, path)))?;
        if newest.as_ref().is_none_or(|n| at > n.0) {
            newest = Some((at, shown(root, path)));
        }
        Ok(())
    };
    let mut seen = HashSet::new();
    let mut todo = vec![root.to_path_buf()];
    let mut looked = 0;
    while let Some(dir) = todo.pop() {
        // A build folder of CMake has its cache and no CMakeLists.txt. With both, `cmake .` was run among the sources.
        let build = dir != root && dir.join("CMakeCache.txt").is_file() && !dir.join("CMakeLists.txt").is_file();
        if skip.contains(&dir) || build || !seen.insert(dir.clone()) {
            continue;
        }
        let bad = |e: std::io::Error| format!("The folder {} cannot be read: {e}", shown(root, &dir));
        for e in std::fs::read_dir(&dir).map_err(bad)? {
            let e = e.map_err(bad)?;
            looked += 1;
            if looked > MOST_FILES {
                return Err(format!("The project has more than {MOST_FILES} files"));
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let (mut path, mut kind) = (e.path(), e.file_type().map_err(bad)?);
            if kind.is_symlink() {
                match reach::through_links(root, &path) {
                    // It leads nowhere, so nothing was built from it.
                    Err(_) => continue,
                    Ok(None) if is_source(&name) || !name.contains('.') => return Err(format!("{} leads to a place that Kernel does not open", shown(root, &path))),
                    Ok(None) => continue,
                    Ok(Some(to)) => {
                        let Ok(m) = std::fs::symlink_metadata(&to) else { continue };
                        (path, kind) = (to, m.file_type());
                    }
                }
            }
            if kind.is_dir() {
                if !matches!(&*name, "node_modules" | "_deps" | "CMakeFiles") {
                    todo.push(path);
                }
            } else if kind.is_file() && is_source(&name) {
                take(&path)?;
            }
        }
    }
    let list = built_in.map(|d| (d, d.join("compile_commands.json"))).filter(|l| l.1.is_file());
    let Some((built_in, list)) = list else { return Ok(Sources { newest, gone: None }) };
    let mut gone: Vec<String> = vec![];
    for (from, file) in listed(root, &list)? {
        // What a build writes into its own folder is not a source. That is asked of the real path: one may begin in the build
        // folder and leave it.
        match reach::through_links(root, &file) {
            Ok(Some(to)) => {
                if to.is_file() && !skip.iter().any(|d| to.starts_with(d)) {
                    take(&to)?;
                }
            }
            Ok(None) => {}
            Err(e) => {
                // CMake writes the build folder, or one in it, beside each file. A database of a different computer names a folder
                // that is not this one, and its files say nothing about the ones here.
                if !matches!(reach::through_links(root, &from), Ok(Some(d)) if d.starts_with(built_in)) {
                    continue;
                }
                let at = place_of_gone(root, &file);
                if !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) {
                    return Err(format!("{} cannot be read: {e}", shown(root, &at)));
                }
                let made = skip.iter().any(|d| at.starts_with(d)) || (at.starts_with(built_in) && !at.starts_with(root));
                if !made {
                    gone.push(shown(root, &at));
                }
            }
        }
    }
    Ok(Sources { newest, gone: gone.into_iter().min() })
}

/// The folder that the compiler wrote as nothing or as `.`, as with `-ffile-prefix-map=${CMAKE_SOURCE_DIR}=.`: then the build
/// folder `/work/fw/build/Debug` is `./build/Debug` in the debug information, and this is `/work/fw`. None when `from` is not
/// the end of the build folder.
fn shortened<'a>(built_in: &'a Path, from: &str) -> Option<&'a Path> {
    let from = Path::new(from);
    let end = from.strip_prefix(".").unwrap_or(from);
    built_in.ancestors().nth(end.components().count()).filter(|_| built_in.ends_with(end))
}

/// Where a file would be that is not there: the links of the folders above it are followed as far as these are there.
fn place_of_gone(root: &Path, file: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for c in file.components() {
        if c == Component::ParentDir {
            plain.pop();
        } else {
            plain.push(c);
        }
    }
    for up in plain.ancestors().skip(1) {
        if let (Ok(Some(to)), Ok(rest)) = (reach::through_links(root, up), plain.strip_prefix(up)) {
            return to.join(rest);
        }
    }
    plain
}

/// The files that a compile_commands.json names, each with the folder that it was compiled from. One on a different computer is
/// left out before the disk is asked.
fn listed(root: &Path, list: &Path) -> Result<HashSet<(PathBuf, PathBuf)>, String> {
    let bad = |e: String| format!("{} cannot be read: {e}", shown(root, list));
    let size = std::fs::metadata(list).map_err(|e| bad(e.to_string()))?.len();
    if size > LARGEST_DATABASE {
        return Err(bad("it is larger than 64 MB".into()));
    }
    let text = std::fs::read_to_string(list).map_err(|e| bad(e.to_string()))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| bad(e.to_string()))?;
    let one = |e: &serde_json::Value| {
        let dir = reach::near(root, e["directory"].as_str().unwrap_or("."))?;
        let file = reach::near(&dir, e["file"].as_str()?)?;
        Some((dir, file))
    };
    Ok(v.as_array().into_iter().flatten().filter_map(one).collect())
}

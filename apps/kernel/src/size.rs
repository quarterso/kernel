//! Where the flash and RAM went (next version, feature 6, engine side). The project's last build is read with
//! `quarter-elf-size`: the ELF its tool left, the linker's map beside it when there is one, and the compiler's `.su`
//! stack files. What cannot be counted without a file that is not there is said, never shown as zero.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use quarter_elf_size as es;

use crate::upload::Tool;

/// How many of the largest files, functions and objects are kept.
const TOP: usize = 12;

/// One build's memory.
#[derive(Debug, Clone)]
pub struct Size {
    pub elf: PathBuf,
    pub map: Option<PathBuf>,
    pub total: es::Use,
    /// Flash and RAM from the start of the first section to the end of the last, so with the gaps between the sections, which
    /// `total` leaves out. The ELF does not say where a memory begins, so what is free before the first section is not in it.
    /// Sections that are [`APART`] or more from each other are in two memories: each part is then counted by itself.
    pub reach: (u64, u64),
    /// text, data and bss as `size` (and `arm-none-eabi-size`) prints them.
    pub berkeley: es::Berkeley,
    /// How full each memory of the chip is, from the map. Empty when no map names them.
    pub regions: Vec<es::RegionUse>,
    /// Bytes per compiled file, from the map.
    pub files: Option<es::Files>,
    /// The largest named pieces in flash and in RAM. What takes both, such as an initialised variable, is in both.
    pub in_flash: Vec<(String, u64)>,
    pub in_ram: Vec<(String, u64)>,
    /// From `.su` files, the largest first. None without them.
    pub stacks: Option<es::Stacks>,
    /// What these numbers do not count, and why, in plain words.
    pub not_counted: Vec<String>,
    /// The map has the sections of the ELF at other addresses.
    moved: bool,
    elf_read: Arc<es::Elf>,
}

/// Where the linker's map can be beside the ELF: `blink.map`, or `blink.elf.map` as the Pico SDK names it.
fn maps_of(elf: &Path) -> Vec<PathBuf> {
    let mut whole = elf.as_os_str().to_owned();
    whole.push(".map");
    let mut all = vec![elf.with_extension("map"), PathBuf::from(whole)];
    all.dedup();
    all
}

fn map_beside(elf: &Path) -> Option<PathBuf> {
    maps_of(elf).into_iter().find(|m| m.is_file())
}

/// Said when the tool of a project has left no ELF.
pub const NO_BUILD: &str = "There is no build yet: build the project once, then look again.";

/// Reads the last build of a project, by the tool that builds it.
pub fn read(tool: Tool, root: &Path) -> Result<Size, String> {
    read_build(tool, &crate::monitor::elf_of(tool, root).ok_or_else(|| NO_BUILD.to_string())?)
}

/// The files that the size of a build and its checks are read from: the ELF, the map beside it, and the files with the limits and
/// the rules. One that is not there is named too, as it can appear.
pub fn behind(root: &Path, elf: Option<&Path>) -> Vec<PathBuf> {
    let build = elf.into_iter().flat_map(|e| std::iter::once(e.to_path_buf()).chain(maps_of(e)));
    build.chain([crate::gate::FILE, crate::budget::FILE, crate::stack_budget::FILE].map(|f| root.join(f))).collect()
}

/// What the answers about a build rest on besides the files of [`behind`]: the sources of the build and the checked-out
/// commit. None of them is read by the checks themselves, so a change of them has to be looked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stands {
    /// Why the ELF may not be the build that is wanted, as [`crate::cmake_build::doubt`] says it.
    pub doubt: Option<String>,
    /// The checked-out commit and which files are not committed. None without a gate, as only the gate asks for it, and
    /// where Git has no answer.
    pub commit: Option<String>,
}

impl Stands {
    pub fn of(root: &Path, elf: &Path) -> Stands {
        let git = quarter_engine::git::reads(root);
        let commit = || Some(git.text(&["rev-parse", "HEAD"]).ok()? + &git.text(&["status", "--porcelain", "--untracked-files=no"]).ok()?);
        Stands { doubt: crate::cmake_build::doubt(root, elf), commit: if root.join(crate::gate::FILE).is_file() { commit() } else { None } }
    }

    /// Why answers that rested on this do not count any more, as a sentence. None when all is as it was.
    pub fn since(&self, now: &Stands) -> Option<String> {
        if self.doubt != now.doubt {
            return Some(now.doubt.clone().unwrap_or_else(|| "What spoke against this build is gone.".into()));
        }
        (self.commit != now.commit).then(|| "The checked-out commit, or which files are not committed, is not what it was.".into())
    }
}

/// Reads the ELF that this tool left.
pub fn read_build(tool: Tool, elf: &Path) -> Result<Size, String> {
    let hint = match tool {
        Tool::PlatformIo => "add `build_flags = -Wl,-Map,${BUILD_DIR}/firmware.map` to platformio.ini",
        Tool::CargoEmbed => "add `-C link-arg=-Map=<name>.map` to the rustflags in .cargo/config.toml",
        _ => "link with -Wl,-Map=<name>.map",
    };
    read_files(elf, map_beside(elf).as_deref(), elf.parent(), hint)
}

/// Reads one ELF with the map and the stack files beside it, for a project whose tool does not say where its build is.
pub fn of_elf(elf: &Path) -> Result<Size, String> {
    read_files(elf, map_beside(elf).as_deref(), elf.parent(), "link with -Wl,-Map=<name>.map")
}

/// Reads an ELF, its map and the stack files in a folder. `hint` says how to get a map when there is none.
pub fn read_files(elf_path: &Path, map_path: Option<&Path>, stacks_in: Option<&Path>, hint: &str) -> Result<Size, String> {
    let elf = es::Elf::open(elf_path)?;
    // Counted from these, a build had 0 B in flash and passed every limit.
    let no_program = |why: &str| Err(format!("{}: {why}, so its size says nothing of what goes into the chip. Give the linked program", elf_path.display()));
    if elf.form == es::Form::Object {
        return no_program("this is a compiled part (.o), not the linked program");
    }
    // A note, such as the build ID, keeps its bytes in a file with only the debug information.
    if !elf.sections.iter().any(|s| s.flash && s.size > 0 && !s.name.starts_with(".note")) {
        return no_program("it holds no bytes for the flash, as a file with only the debug information does");
    }
    let map = map_path.map(es::Map::open).transpose()?;
    let mut not_counted = vec![];
    let regions = match &map {
        Some(m) => {
            // GNU ld lists a memory without bounds as *default*: it says nothing of the chip.
            let named: Vec<es::Region> = m.regions.iter().filter(|r| !r.name.starts_with('*') && r.length > 0 && r.length < u64::from(u32::MAX)).cloned().collect();
            if named.is_empty() {
                not_counted.push("How full the chip is: the map does not name its memories (LLVM lld writes none).".to_string());
            }
            let (full, outside) = es::region_use(&elf, &named);
            // What is neither flash nor RAM, as the fuses of an AVR, is said below.
            let lost: Vec<String> = outside.iter().filter(|_| !named.is_empty()).filter_map(|n| elf.sections.iter().find(|s| s.name == *n && (s.flash || s.ram))).map(|s| format!("{} {} B", s.name, s.size)).collect();
            if !lost.is_empty() {
                not_counted.push(format!("In none of the memories that the map names, or loaded from outside of them: {}.", lost.join(", ")));
            }
            full
        }
        None => {
            not_counted.push(format!("Bytes per source file, and how full the chip is: there is no map file beside {}. To get one, {hint}.", file_name(elf_path)));
            vec![]
        }
    };
    let files = map.as_ref().map(|m| es::by_file(&elf, m));
    if let Some(f) = files.as_ref().filter(|f| !f.notes.is_empty()) {
        not_counted.push(format!("By source file, not checked: {}", f.notes.iter().take(3).map(String::as_str).collect::<Vec<_>>().join(" ")));
    }
    // A map of a build with another linker script can agree in every size, and its memories are then of another place.
    let moved = map.as_ref().is_some_and(|m| {
        elf.sections.iter().filter(|s| s.class != es::Class::NotLoaded && s.size > 0).any(|s| {
            let at: Vec<u64> = m.sections.iter().filter(|o| o.name == s.name && o.size > 0).map(|o| o.address).collect();
            !at.is_empty() && !at.contains(&s.address)
        })
    });
    if moved {
        not_counted.push("How full the chip is, not checked: the map has sections of this program at other addresses, so it is of another build.".to_string());
    }
    // On an AVR: its EEPROM, fuses, lock bits and signature.
    let apart: Vec<String> = elf.sections.iter().filter(|s| s.class != es::Class::NotLoaded && s.size > 0 && !s.flash && !s.ram).map(|s| format!("{} {} B", s.name, s.size)).collect();
    if !apart.is_empty() {
        not_counted.push(format!("What is neither flash nor RAM: {}.", apart.join(", ")));
    }
    let stacks = stacks_in.and_then(|d| es::Stacks::folder(d).ok()).filter(|s| !s.frames.is_empty());
    if stacks.is_none() {
        not_counted.push("Stack per function: no .su files were found. Build with -fstack-usage to get them.".to_string());
    }
    not_counted.push("The heap, and the stack while the program runs, unless the linker script keeps room for them.".to_string());
    let piece_in = |ram: bool| {
        // A variable that begins with a value takes flash and RAM both, so it is in both lists.
        let mut v: Vec<(String, u64)> = elf.pieces().into_iter().filter(|s| s.section.and_then(|i| elf.sections.get(i)).is_some_and(|sec| if ram { sec.ram } else { sec.flash })).map(|s| (es::plain_name(&s.name), s.size)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.truncate(TOP);
        v
    };
    let (in_flash, in_ram) = (piece_in(false), piece_in(true));
    Ok(Size {
        elf: elf_path.to_path_buf(),
        map: map_path.map(Path::to_path_buf),
        total: es::total(&elf),
        reach: reach(&elf),
        berkeley: es::berkeley(&elf),
        regions,
        files,
        in_flash,
        in_ram,
        stacks,
        not_counted,
        moved,
        elf_read: Arc::new(elf),
    })
}

impl Size {
    /// Whether the map is of another build than the ELF: what it says of the memories may then be old.
    pub fn map_is_of_another_build(&self) -> bool {
        self.moved || self.files.as_ref().is_some_and(|f| f.notes.first().is_some_and(|n| n == es::UNFIT))
    }

    /// The bytes of one section of the ELF, by its name (`.bss`). None when the ELF has no such section.
    pub fn section(&self, name: &str) -> Option<u64> {
        self.elf_read.sections.iter().find(|s| s.name == name).map(|s| s.size)
    }
}

/// A hole of 128 MiB or more between two sections is the room between two memories, and no gap that the linker counts: from
/// the CCM RAM of an STM32F4 to its SRAM, or from its flash to one outside of the chip. A smaller hole can be inside of one
/// memory, as a large flash outside of the chip, so it is counted.
pub const APART: u64 = 128 << 20;

/// Flash and RAM with the gaps between the sections: see [`Size::reach`].
fn reach(elf: &es::Elf) -> (u64, u64) {
    let span = |mut parts: Vec<(u64, u64)>| {
        parts.sort_unstable();
        let (mut sum, mut until) = (0u64, None::<u64>);
        for (from, size) in parts {
            let end = from.saturating_add(size);
            sum = sum.saturating_add(match until {
                Some(u) if from.saturating_sub(u) < APART => end.saturating_sub(u),
                _ => size,
            });
            until = Some(until.map_or(end, |u| u.max(end)));
        }
        sum
    };
    // Data with one address, that of the RAM: the ELF does not say where in the flash it is stored, so only its size counts.
    let (unplaced, placed): (Vec<_>, Vec<_>) = elf.sections.iter().filter(|s| s.flash && s.size > 0).partition(|s| s.ram && s.load == s.address);
    let flash = unplaced.iter().fold(span(placed.iter().map(|s| (s.load, s.size)).collect()), |n, s| n.saturating_add(s.size));
    (flash, span(elf.sections.iter().filter(|s| s.ram && s.size > 0).map(|s| (s.address, s.size)).collect()))
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// What changed from one build to the next.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Grew {
    /// The sections added up, in flash and in RAM. The gaps between them are not counted.
    pub flash: i128,
    pub ram: i128,
    /// Compiled files by bytes of flash and of RAM more, the largest change first. Empty without both maps.
    pub files: Vec<(String, i128, i128)>,
    /// Functions and objects by bytes more.
    pub symbols: Vec<(String, i128)>,
    pub stacks: Vec<(String, i128)>,
    /// Each memory of the chip, by bytes more (reach, as the linker counts it). Only memories both maps name.
    pub regions: Vec<(String, i128)>,
    /// Said when a part could not be compared.
    pub notes: Vec<String>,
}

/// Which build a new one is held against: the one shown before it, when that is another build of the same ELF file. The ELF of
/// another path is another environment, so another board or another program: its size says nothing of growth. `shown` is what
/// the page has now, `before` what that one is held against.
pub fn build_before(shown: Option<&Arc<Size>>, before: Option<&Arc<Size>>, new: &Size) -> Option<Arc<Size>> {
    match shown {
        Some(s) if s.elf != new.elf => None,
        Some(s) if s.berkeley != new.berkeley || s.total != new.total => Some(s.clone()),
        _ => before.cloned(),
    }
}

/// "uno/firmware.elf": every environment of PlatformIO names its ELF the same, so its folder is said too.
pub fn build_name(elf: &Path) -> String {
    short_file(&elf.to_string_lossy())
}

pub fn grew(before: &Size, after: &Size) -> Grew {
    let d = es::compare(&before.elf_read, &after.elf_read);
    let mut notes = vec![];
    let files = match (&before.files, &after.files) {
        (Some(b), Some(a)) if !(b.notes.is_empty() && a.notes.is_empty()) => {
            notes.push("Not by file: the map of one of the two builds does not fit its program.".to_string());
            vec![]
        }
        (Some(b), Some(a)) => es::compare_files(b, a).into_iter().map(|c| {
            let (f, r) = c.delta();
            (c.name, f, r)
        }).take(TOP).collect(),
        _ => {
            notes.push("Not by file: one of the two builds has no map.".to_string());
            vec![]
        }
    };
    let stacks = match (&before.stacks, &after.stacks) {
        (Some(b), Some(a)) => es::compare_stacks(b, a).into_iter().map(|c| (c.name.clone(), c.delta())).take(TOP).collect(),
        _ => vec![],
    };
    Grew {
        flash: i128::from(after.total.flash) - i128::from(before.total.flash),
        ram: i128::from(after.total.ram) - i128::from(before.total.ram),
        files,
        symbols: d.symbols.iter().map(|c| (es::plain_name(&c.name), c.delta())).filter(|c| c.1 != 0).take(TOP).collect(),
        stacks,
        regions: before.regions.iter().filter_map(|b| after.regions.iter().find(|a| a.region.name == b.region.name).map(|a| (b.region.name.clone(), i128::from(a.reach) - i128::from(b.reach)))).collect(),
        notes,
    }
}

/// `.pio/build/uno/src/main.cpp.o` is `src/main.cpp.o`: the folders of the build say nothing.
pub fn short_file(name: &str) -> String {
    let parts: Vec<&str> = name.split(['/', '\\']).collect();
    parts[parts.len().saturating_sub(2)..].join("/")
}

/// One memory of the chip as the window and the report say it.
pub fn region_line(used: u64, of: u64, over: u64) -> String {
    if over > 0 {
        format!("{} of {}: {} too much", bytes(used), bytes(of), bytes(over))
    } else {
        let share = if of == 0 { 0. } else { (used as f64 / of as f64).min(1.) };
        format!("{} of {} ({:.1}%)", bytes(used), bytes(of), share * 100.)
    }
}

/// The rows under "Since the build before": what grew in each memory, then by file (by function when there is no map).
/// Each is a name, the words, and the bytes (their sign gives the colour).
pub fn since_rows(g: &Grew) -> Vec<(String, String, i128)> {
    let mut rows: Vec<(String, String, i128)> = g.regions.iter().map(|(n, d)| (n.clone(), change(*d), *d)).collect();
    let files: Vec<(String, String, i128)> = g.files.iter().take(4).map(|(n, f, r)| (short_file(n), format!("{} flash, {} RAM", change(*f), change(*r)), *f + *r)).collect();
    if files.is_empty() {
        rows.extend(g.symbols.iter().take(4).map(|(n, d)| (n.clone(), change(*d), *d)));
    } else {
        rows.extend(files);
    }
    rows
}

/// The same page as plain text, for a saved report: each memory of the chip, the build before, and what is not counted.
pub fn report(s: &Size, g: Option<&Grew>) -> String {
    let mut out = format!("Where the flash and RAM went: {}\ntext {} B, data {} B, bss {} B\n", file_name(&s.elf), s.berkeley.text, s.berkeley.data, s.berkeley.bss);
    if s.regions.is_empty() {
        out += &format!("Flash {} used, RAM {} used; the chip's size is not known.\n", bytes(s.total.flash), bytes(s.total.ram));
    }
    for r in &s.regions {
        out += &format!("{}: {}\n", r.region.name, region_line(r.reach, r.region.length, r.over));
    }
    match g {
        Some(g) => {
            out += &format!("Since the build before: {} flash, {} RAM\n", change(g.flash), change(g.ram));
            for (n, d, _) in since_rows(g) {
                out += &format!("  {n}: {d}\n");
            }
            for n in &g.notes {
                out += &format!("  {n}\n");
            }
        }
        None => out += "Since the build before: no build before to compare with.\n",
    }
    out += "Not counted:\n";
    for w in &s.not_counted {
        out += &format!("  {w}\n");
    }
    out
}

/// "12.3 KB" for bytes, as people read sizes of firmware: 1 KB is 1024 bytes, as in linker scripts.
pub fn bytes(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.),
        _ => format!("{:.2} MB", n as f64 / 1_048_576.),
    }
}

/// "+1.2 KB" or "-40 B".
pub fn change(n: i128) -> String {
    let sign = if n < 0 { "-" } else { "+" };
    format!("{sign}{}", bytes(n.unsigned_abs().try_into().unwrap_or(u64::MAX)))
}

const USAGE: &str = "usage: kernel-cli memory ELF [--map MAP] [--before ELF [--before-map MAP]]: how full each memory of the chip is, and what grew since the build before";

/// `kernel-cli memory ...`: the report of the Size page as text. What to print, what to print on the error line, the exit code.
pub fn cli(args: &[String]) -> (String, String, i32) {
    match run(args) {
        Ok(out) => (out, String::new(), 0),
        Err(e) => (String::new(), e, 2),
    }
}

fn run(args: &[String]) -> Result<String, String> {
    let (mut elf, mut map, mut before, mut before_map) = (None, None, None, None);
    let mut words = args.iter();
    while let Some(w) = words.next() {
        let mut value = |name: &str| words.next().filter(|v| !v.starts_with("--")).cloned().ok_or_else(|| format!("{name} needs a file"));
        match w.as_str() {
            "--map" => map = Some(value("--map")?),
            "--before" => before = Some(value("--before")?),
            "--before-map" => before_map = Some(value("--before-map")?),
            f if f.starts_with("--") => return Err(format!("memory has no {f}\n\n{USAGE}")),
            file if elf.is_none() => elf = Some(file.to_string()),
            other => return Err(format!("{other} is a second ELF: memory takes one, and --before for the one before")),
        }
    }
    let elf = elf.ok_or_else(|| USAGE.to_string())?;
    let hint = "link with -Wl,-Map=<name>.map";
    let read = |e: &str, m: Option<&String>| read_files(Path::new(e), m.map(Path::new), None, hint).map_err(|x| format!("{e}: {x}"));
    let now = read(&elf, map.as_ref())?;
    let g = before.as_deref().map(|b| read(b, before_map.as_ref()).map(|b| grew(&b, &now))).transpose()?;
    Ok(report(&now, g.as_ref()))
}

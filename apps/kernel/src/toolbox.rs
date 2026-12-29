//! `kernel-cli toolbox [install|update|add NAME|search WORD|remove NAME|env]` (row 18): the platforms, toolchains and libraries of a project, from a
//! list that stands in the project, `toolbox.txt`:
//!
//! ```text
//! index arduino
//! index https://example.com/toolbox-index.txt
//! platform arduino-avr 1.8.6 https://downloads.arduino.cc/cores/avr-1.8.6.tar.bz2 sha256=...
//! tool gcc-arm 14.2.1 https://example.com/gcc-arm-14.2.1.tar.xz sha256=... bin=bin
//! lib  cjson   1.7.18 https://example.com/cjson-1.7.18.tar.gz   sha256=...
//! ```
//!
//! `install` fetches what is missing, holds it against its SHA-256 before it is unpacked, and puts a tool (a compiler, an SDK, a
//! platform) into Kernel's own folder, one folder for each version, so that two projects can have two versions; a library goes
//! into `lib/NAME` of the project. `search` and `add` find things in the indexes and write them into the list, `update` looks
//! there for newer versions. `env` prints the PATH for the tools of this list. Without `--yes` nothing is fetched or written.
//!
//! An index has lines of the same kind, or is one of the JSON indexes of the Arduino world (package_index.json and
//! library_index.json, https://arduino.github.io/arduino-cli/latest/package_index_json-specification/), which many makers of
//! chips publish for their platforms. `index arduino` is the two public ones of Arduino. A platform is called
//! PACKAGER-ARCHITECTURE there, a tool PACKAGER-NAME, and a space in a name becomes _. A platform brings the tools that it
//! names, for this computer, and in just those versions, also when it is updated.
//!
//! Nothing that is unpacked is run. A library that was changed in the project is never replaced. `curl` fetches (https, or a
//! file: address), and `tar` unpacks; a zip is read here.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::field;

pub const USAGE: &str = "kernel-cli toolbox [--repo FOLDER]                     what the project needs, and what is here\nkernel-cli toolbox install [--yes] [--repo FOLDER]     fetch what is missing\nkernel-cli toolbox update [NAME ...] [--yes]           newer versions from the index\nkernel-cli toolbox search WORD                         what the indexes have\nkernel-cli toolbox add NAME[@VERSION] ... [--yes]      put it into the list and fetch it, a platform with its tools\nkernel-cli toolbox remove NAME [--yes]                 take a tool or a library away\nkernel-cli toolbox env                                 the PATH for these tools\n\nThe list is toolbox.txt in the project: platform|tool|lib NAME VERSION ADDRESS sha256=SUM [bin=FOLDER], index ADDRESS, and index arduino for the public indexes of Arduino.\n\nExit 0 all is here or done, 3 a sum is wrong or a library was changed, 5 something is missing or newer and nothing was done, 2 bad input.";

const LIST: &str = "toolbox.txt";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The public indexes of Arduino: platforms with their toolchains, and libraries.
const ARDUINO: [&str; 2] = ["https://downloads.arduino.cc/packages/package_index.json", "https://downloads.arduino.cc/libraries/library_index.json"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Platform,
    Tool,
    Lib,
}

impl Kind {
    fn word(self) -> &'static str {
        match self { Kind::Platform => "platform", Kind::Tool => "tool", Kind::Lib => "lib" }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Item {
    kind: Kind,
    name: String,
    version: String,
    from: String,
    sum: String,
    bin: Option<String>,
}

impl Item {
    fn lib(&self) -> bool {
        self.kind == Kind::Lib
    }

    fn line(&self) -> String {
        format!("{} {} {} {} sha256={}{}", self.kind.word(), self.name, self.version, self.from, self.sum, self.bin.as_ref().map(|b| format!(" bin={b}")).unwrap_or_default())
    }
}

fn plain(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(['.', '-']) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

fn address(s: &str) -> Result<&str, String> {
    // file:////host/share is another computer on Windows, which only looking at it signs in at.
    if (s.starts_with("https://") || s.starts_with("file:///") && !s.starts_with("file:////") && !s.contains('\\')) && s.bytes().all(|b| b.is_ascii_graphic()) { Ok(s) } else { Err(format!("{s}: an address begins with https:// or file:///")) }
}

/// The indexes and the items of a list. A line that is not understood is refused with its number.
fn read(text: &str, name: &str) -> Result<(Vec<String>, Vec<Item>), String> {
    let (mut index, mut out): (Vec<String>, Vec<Item>) = (vec![], vec![]);
    for (n, l) in text.lines().enumerate() {
        let bad = |why: &str| format!("{name}: line {}: {why}", n + 1);
        let words: Vec<&str> = l.split_whitespace().collect();
        match words[..] {
            [] => {}
            [w, ..] if w.starts_with('#') => {}
            ["index", "arduino"] => index.extend(ARDUINO.map(String::from)),
            ["index", at] => index.push(address(at).map_err(|e| bad(&e))?.to_string()),
            [kind @ ("platform" | "tool" | "lib"), item, version, from, sum, ref more @ ..] => {
                let bin = match more {
                    [] => None,
                    [b] => Some(b.strip_prefix("bin=").filter(|b| b.split('/').all(plain)).ok_or_else(|| bad("behind the sum stands bin=FOLDER"))?.to_string()),
                    _ => return Err(bad("there are too many words")),
                };
                if !plain(item) || !plain(version) {
                    return Err(bad("a name and a version have letters, digits, ., _, + and -"));
                }
                let sum = sum.strip_prefix("sha256=").filter(|s| is_sum(s)).ok_or_else(|| bad("the sum is sha256= and 64 digits"))?;
                out.push(Item { kind: match kind { "lib" => Kind::Lib, "tool" => Kind::Tool, _ => Kind::Platform }, name: item.into(), version: version.into(), from: address(from).map_err(|e| bad(&e))?.into(), sum: sum.into(), bin });
            }
            _ => return Err(bad("write platform|tool|lib NAME VERSION ADDRESS sha256=SUM [bin=FOLDER]")),
        }
    }
    Ok((index, out))
}

fn is_sum(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What the indexes have.
#[derive(Default)]
struct Shelf {
    items: Vec<Item>,
    /// The tools of a platform, by its name and version: the name and the version of each.
    needs: BTreeMap<(String, String), Vec<(String, String)>>,
}

/// How well a build for `host` fits this computer: 0 not at all.
fn fits(host: &str, os: &str, arch: &str) -> u8 {
    let system = match os {
        "linux" => host.contains("linux"),
        "macos" => host.contains("darwin"),
        "windows" => host.contains("mingw") || host.contains("cygwin"),
        _ => false,
    };
    let own = match arch {
        "x86_64" => host.starts_with("x86_64"),
        "aarch64" => host.starts_with("aarch64") || host.starts_with("arm64"),
        _ => false,
    };
    match (system, own) {
        (false, _) => 0,
        (true, true) => 2,
        // Windows runs programs of 32 bits, and Macs with Apple chips run those for Intel.
        (true, false) if os == "windows" && (host.starts_with("i686") || host.starts_with("i386")) || os == "macos" && arch == "aarch64" && host.starts_with("x86_64") => 1,
        _ => 0,
    }
}

/// An index of the Arduino world. An entry that this command cannot fetch and check is left out.
fn arduino(text: &str, shelf: &mut Shelf) -> Result<(), String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("the index is cut or no JSON: {e}"))?;
    if !v["packages"].is_array() && !v["libraries"].is_array() {
        return Err("the index has neither packages nor libraries".into());
    }
    let none = vec![];
    let list = |v: &'_ Value| -> Vec<Value> { v.as_array().unwrap_or(&none).clone() };
    let word = |v: &Value| v.as_str().unwrap_or_default().replace(' ', "_");
    let item = |kind: Kind, name: String, version: &Value, file: &Value| -> Option<Item> {
        let from = file["url"].as_str()?;
        // The sum comes from the index, so an old address is as good over https.
        let from = from.strip_prefix("http://").map_or_else(|| from.to_string(), |r| format!("https://{r}"));
        let (method, sum) = file["checksum"].as_str()?.split_once(':')?;
        let (sum, version) = (sum.to_lowercase(), version.as_str()?.to_string());
        (method.eq_ignore_ascii_case("SHA-256") && is_sum(&sum) && plain(&name) && plain(&version) && address(&from).is_ok()).then_some(Item { kind, name, version, from, sum, bin: None })
    };
    for p in list(&v["packages"]) {
        let packager = word(&p["name"]);
        for x in list(&p["platforms"]) {
            let Some(i) = item(Kind::Platform, format!("{packager}-{}", word(&x["architecture"])), &x["version"], &x) else { continue };
            let needs = list(&x["toolsDependencies"]).iter().map(|t| (format!("{}-{}", word(&t["packager"]), word(&t["name"])), word(&t["version"]))).collect();
            shelf.needs.insert((i.name.clone(), i.version.clone()), needs);
            shelf.items.push(i);
        }
        for t in list(&p["tools"]) {
            let best = list(&t["systems"]).into_iter().map(|s| (fits(s["host"].as_str().unwrap_or_default(), std::env::consts::OS, std::env::consts::ARCH), s)).filter(|x| x.0 > 0).max_by_key(|x| x.0);
            shelf.items.extend(best.and_then(|(_, s)| item(Kind::Tool, format!("{packager}-{}", word(&t["name"])), &t["version"], &s)));
        }
    }
    for l in list(&v["libraries"]) {
        shelf.items.extend(item(Kind::Lib, word(&l["name"]), &l["version"], &l));
    }
    Ok(())
}

/// The newest of a kind and name, above `now` when that is given. One before a release only for somebody who has one, or when
/// there is nothing else.
fn newest<'a>(shelf: &'a Shelf, kind: Option<Kind>, name: &str, now: Option<&str>) -> Option<&'a Item> {
    let now = now.map(numbers);
    let mine: Vec<((Vec<u64>, bool), &'a Item)> = shelf.items.iter().filter(|k| kind.is_none_or(|x| x == k.kind) && k.name == name).map(|k| (numbers(&k.version), k)).collect();
    let best = |early: bool| mine.iter().filter(|((n, e), _)| (early || !e) && now.as_ref().is_none_or(|(m, was)| n > m || n == m && *was && !e)).max_by(|a, b| a.0.0.cmp(&b.0.0).then(b.0.1.cmp(&a.0.1))).map(|x| x.1);
    match &now {
        Some((_, early)) => best(*early),
        None => best(false).or_else(|| best(true)),
    }
}

/// The numbers of a version, and whether it is one before the release, such as 2.0.0-rc1.
fn numbers(v: &str) -> (Vec<u64>, bool) {
    let early = ["rc", "alpha", "beta", "dev", "pre"].iter().any(|w| v.to_lowercase().contains(w));
    (v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().unwrap_or(u64::MAX)).collect(), early)
}

fn hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// One sum over the names and the bytes of everything in a folder.
fn tree(folder: &Path) -> Result<String, String> {
    let (mut all, mut next) = (BTreeMap::new(), vec![folder.to_path_buf()]);
    while let Some(d) = next.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?.flatten() {
            let (p, kind) = (e.path(), e.file_type().map_err(|e| e.to_string())?);
            let rel = p.strip_prefix(folder).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            if kind.is_dir() {
                next.push(p);
            } else if kind.is_symlink() {
                all.insert(rel, format!("-> {}", std::fs::read_link(&p).map_err(|e| e.to_string())?.display()));
            } else if !kind.is_file() {
                return Err(format!("{} is a pipe or a device, and is not read", p.display()));
            } else {
                all.insert(rel, hex(&std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?));
            }
        }
    }
    Ok(hex(all.iter().map(|(p, s)| format!("{p}\n{s}\n")).collect::<String>().as_bytes()))
}

/// How much of the sum of an archive is in the name of a tool's folder. What is there is used without looking at it again, by
/// every project that names it. 12 digits are 48 bits: an archive of somebody else's with the same 12 can be made in days.
const KEPT: usize = 32;

struct Room {
    root: PathBuf,
    /// Kernel's folder for tools, which all projects share: NAME/VERSION-SUM.
    tools: PathBuf,
}

/// What is here of an item.
#[derive(Debug, Clone, PartialEq)]
enum Here {
    Yes,
    No,
    /// A library of another version, which nobody has changed.
    Other(String),
    Changed,
    /// A folder is there that was not put there by this command.
    Foreign,
}

impl Room {
    fn place(&self, i: &Item) -> PathBuf {
        if i.lib() { self.root.join("lib").join(&i.name) } else { self.tools.join(&i.name).join(format!("{}-{}", i.version, &i.sum[..KEPT])) }
    }

    /// What was written down when a library was unpacked: its version, the sum of its archive and the sum of its files.
    fn note(&self, name: &str) -> PathBuf {
        self.root.join("lib").join(format!(".{name}.toolbox"))
    }

    fn here(&self, i: &Item) -> Result<Here, String> {
        let at = self.place(i);
        // A project can bring its folder lib as a link: what is put or deleted there would lie outside of the project.
        if i.lib() && self.root.join("lib").is_symlink() {
            return Err("lib is a link in this project: nothing is put there or deleted there".into());
        }
        if at.symlink_metadata().is_err() {
            return Ok(Here::No);
        }
        if i.lib() && at.is_symlink() {
            return Ok(Here::Foreign);
        }
        if !i.lib() {
            // It is moved there whole, so it is whole when it is there.
            return Ok(Here::Yes);
        }
        let Ok(note) = std::fs::read_to_string(self.note(&i.name)) else { return Ok(Here::Foreign) };
        let words: Vec<&str> = note.split_whitespace().collect();
        let [version, archive, files] = words[..] else { return Ok(Here::Foreign) };
        Ok(if tree(&at)? != files {
            Here::Changed
        } else if archive == i.sum {
            Here::Yes
        } else {
            Here::Other(version.to_string())
        })
    }

    /// Fetches an address into a file. Only https and file: are followed, also behind a redirect.
    fn fetch(&self, from: &str, to: &Path) -> Result<(), String> {
        let out = Command::new(crate::tools::absolute("curl")?).args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https,file", "--proto-redir", "=https", "--output"]).arg(to).args(["--", from]).stdin(Stdio::null()).output().map_err(|e| format!("curl: {e}"))?;
        if out.status.success() { Ok(()) } else { Err(format!("{from} was not fetched: {}", String::from_utf8_lossy(&out.stderr).trim())) }
    }

    /// Fetches, checks, unpacks beside the place, and moves it there. False: the sum is another one.
    fn install(&self, i: &Item) -> Result<bool, String> {
        let at = self.place(i);
        let parent = at.parent().ok_or("no folder")?;
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        let part = parent.join(format!(".part-{}-{}", i.name, std::process::id()));
        let _ = std::fs::remove_dir_all(&part);
        let done = (|| -> Result<bool, String> {
            let files = part.join("files");
            std::fs::create_dir_all(&files).map_err(|e| format!("{}: {e}", files.display()))?;
            let archive = part.join("archive");
            self.fetch(&i.from, &archive)?;
            if hex(&std::fs::read(&archive).map_err(|e| e.to_string())?) != i.sum {
                return Ok(false);
            }
            unpack(&archive, &files).map_err(|e| format!("{} {} was not unpacked: {e}", i.name, i.version))?;
            // Archives have one folder at the top as a rule: what is in it is meant.
            let top: Vec<PathBuf> = std::fs::read_dir(&files).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
            let whole = match top.as_slice() {
                [] => return Err(format!("{} {}: the archive is empty", i.name, i.version)),
                [one] if one.is_dir() && !one.is_symlink() => one.clone(),
                _ => files.clone(),
            };
            stays_inside(&whole)?;
            if let Some(b) = i.bin.as_ref().filter(|b| !whole.join(b).is_dir()) {
                return Err(format!("{} {} has no folder {b}", i.name, i.version));
            }
            let note = if i.lib() { Some(format!("{} {} {}\n", i.version, i.sum, tree(&whole)?)) } else { None };
            // A library of another version, held against its sum by the caller, makes room.
            if i.lib() && at.exists() {
                std::fs::rename(&at, part.join("old")).map_err(|e| format!("{}: {e}", at.display()))?;
            }
            std::fs::rename(&whole, &at).map_err(|e| format!("{}: {e}", at.display()))?;
            if let Some(n) = note {
                crate::sheet::replace(&self.note(&i.name), n.as_bytes())?;
            }
            Ok(true)
        })();
        let _ = std::fs::remove_dir_all(&part);
        done
    }
}

fn unpack(archive: &Path, to: &Path) -> Result<(), String> {
    let mut f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let mut head = [0u8; 4];
    // A file that is shorter than this is left to tar, which says what is wrong with it.
    if f.read_exact(&mut head).is_ok() && head == *b"PK\x03\x04" {
        let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| e.to_string())?;
        for n in 0..z.len() {
            let e = z.by_index(n).map_err(|e| e.to_string())?;
            if e.unix_mode().is_some_and(|m| m & 0o170_000 == 0o120_000) {
                return Err("the zip has a link in it".into());
            }
        }
        return z.extract(to).map_err(|e| e.to_string());
    }
    let out = Command::new(crate::tools::absolute("tar")?).arg("-xf").arg(archive).arg("-C").arg(to).stdin(Stdio::null()).output().map_err(|e| format!("tar: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// No link of an unpacked archive may lead out of it.
fn stays_inside(folder: &Path) -> Result<(), String> {
    let real = crate::place::real(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut next = vec![folder.to_path_buf()];
    while let Some(d) = next.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| e.to_string())?.flatten() {
            let (p, kind) = (e.path(), e.file_type().map_err(|e| e.to_string())?);
            if kind.is_dir() {
                next.push(p);
            } else if kind.is_symlink() {
                let to = std::fs::read_link(&p).map_err(|e| e.to_string())?;
                // Where "a" is a link, "a/.." is not the folder that the words say. Where it leads counts, and one that leads to
                // nothing may not turn back behind a name.
                let turns = to.components().skip_while(|c| !matches!(c, std::path::Component::Normal(_))).any(|c| c == std::path::Component::ParentDir);
                if crate::place::real(&p).map_or(turns, |r| !r.starts_with(&real)) {
                    return Err(format!("the archive has a link that leads out of it: {} -> {}", p.display(), to.display()));
                }
                let mut depth = d.strip_prefix(folder).map_or(0, |r| r.components().count() as i64);
                for c in to.components() {
                    match c {
                        std::path::Component::Normal(_) => depth += 1,
                        std::path::Component::ParentDir => depth -= 1,
                        std::path::Component::CurDir => {}
                        _ => depth = -1,
                    }
                    if depth < 0 {
                        return Err(format!("the archive has a link that leads out of it: {} -> {}", p.display(), to.display()));
                    }
                }
            }
        }
    }
    Ok(())
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo"], &["yes"], USAGE)?;
    let repo = o.one("repo")?.unwrap_or(".");
    let root = std::path::absolute(repo).and_then(crate::place::real).map_err(|e| format!("{repo}: {e}"))?;
    let list = root.join(LIST);
    let text = std::fs::read_to_string(&list).map_err(|e| format!("{}: {e}\n\n{USAGE}", list.display()))?;
    let (index, items) = read(&text, LIST)?;
    if let Some(i) = items.iter().enumerate().find(|(n, i)| items[..*n].iter().any(|x| x.name == i.name)).map(|x| x.1) {
        return Err(format!("{LIST}: {} is there twice", i.name));
    }
    let room = Room { root, tools: crate::api::data_dir().ok_or("Kernel's data folder cannot be found")?.join("toolbox") };
    let words: Vec<&str> = o.pos.iter().map(String::as_str).collect();
    let yes = o.flag("yes");
    match words[..] {
        [] | ["install"] => install(&room, &items, words.is_empty(), yes),
        ["update", ref names @ ..] => update(&room, &list, &text, &index, &items, names, yes),
        ["add", ref names @ ..] if !names.is_empty() => add(&room, &list, &text, &index, &items, names, yes),
        ["search", word] => search(&shelf(&room, &index)?, word),
        ["remove", name] => remove(&room, items.iter().find(|i| i.name == name).ok_or_else(|| format!("{LIST} has no {name}"))?, yes),
        ["env"] => {
            let mut folders = vec![];
            for i in items.iter().filter(|i| i.kind == Kind::Tool || i.kind == Kind::Platform && i.bin.is_some()) {
                if room.here(i)? != Here::Yes {
                    return Ok((format!("Not checked: {} {} is not here. kernel-cli toolbox install --yes fetches it\n", i.name, i.version), 5));
                }
                let at = room.place(i);
                folders.push(match &i.bin {
                    Some(b) => at.join(b),
                    // The indexes of Arduino do not say where the programs are.
                    None if at.join("bin").is_dir() => at.join("bin"),
                    None => at,
                });
            }
            folders.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()));
            let path = std::env::join_paths(folders).map_err(|e| e.to_string())?;
            Ok((format!("{}\n", path.to_string_lossy()), 0))
        }
        _ => Err(USAGE.into()),
    }
}

fn install(room: &Room, items: &[Item], look: bool, yes: bool) -> Result<(String, i32), String> {
    let (mut t, mut code) = (String::new(), 0);
    for i in items {
        let head = format!("{} {}", i.name, i.version);
        let (said, c) = match room.here(i)? {
            Here::Yes => (format!("is here: {}", room.place(i).display()), 0),
            Here::Changed => ("was changed in the project, and is not replaced".to_string(), 3),
            Here::Foreign => (format!("{} is there and was not put there by toolbox: it is not replaced", room.place(i).display()), 3),
            state => {
                let now = if let Here::Other(v) = state { format!("is {v} now") } else { "is not here".into() };
                if look || !yes {
                    (format!("{now}: {}{}", i.from, if look { "" } else { ". Add --yes to fetch it" }), 5)
                } else if room.install(i)? {
                    (format!("is installed: {}", room.place(i).display()), 0)
                } else {
                    ("has another SHA-256 than the list says: nothing was unpacked".to_string(), 3)
                }
            }
        };
        t += &format!("{} {head} {said}\n", match c { 0 => "PASS       ", 3 => "FAIL       ", _ => "Not checked" });
        // A failure counts more than what is only missing.
        code = if code == 3 || c == 3 { 3 } else { code.max(c) };
    }
    if items.is_empty() {
        t += "The list is empty\n";
    }
    Ok((t, code))
}

/// Everything that the indexes of the list have.
fn shelf(room: &Room, index: &[String]) -> Result<Shelf, String> {
    if index.is_empty() {
        return Err(format!("{LIST} names no index, so newer versions are not known: write index ADDRESS, or index arduino"));
    }
    let mut all = Shelf::default();
    for (n, at) in index.iter().enumerate() {
        let part = std::env::temp_dir().join(format!("kernel-toolbox-{}-{n}.txt", std::process::id()));
        let got = room.fetch(at, &part).and_then(|()| std::fs::read_to_string(&part).map_err(|e| e.to_string()));
        let _ = std::fs::remove_file(&part);
        let text = got?;
        if text.trim_start().starts_with('{') {
            arduino(&text, &mut all).map_err(|e| format!("{at}: {e}"))?;
        } else {
            all.items.extend(read(&text, "the index")?.1);
        }
    }
    Ok(all)
}

fn search(shelf: &Shelf, word: &str) -> Result<(String, i32), String> {
    let mut found: BTreeMap<(&str, &str), &Item> = BTreeMap::new();
    for i in shelf.items.iter().filter(|i| i.name.to_lowercase().contains(&word.to_lowercase())) {
        let key = (i.name.as_str(), i.kind.word());
        if !found.contains_key(&key) {
            found.insert(key, newest(shelf, Some(i.kind), &i.name, None).unwrap_or(i));
        }
    }
    if found.is_empty() {
        return Ok((format!("The indexes have nothing with {word} in its name for this computer\n"), 5));
    }
    let mut t: String = found.values().take(40).map(|i| format!("{:<9}{} {}\n", i.kind.word(), i.name, i.version)).collect();
    if found.len() > 40 {
        t += &format!("and {} more\n", found.len() - 40);
    }
    Ok((t, 0))
}

/// The tools of the platforms of a list: the name of each, with the version and the platform that needs it.
fn tied(shelf: &Shelf, items: &[Item]) -> Result<BTreeMap<String, (String, String)>, String> {
    let mut out: BTreeMap<String, (String, String)> = BTreeMap::new();
    for p in items.iter().filter(|i| i.kind == Kind::Platform) {
        for (tool, version) in shelf.needs.get(&(p.name.clone(), p.version.clone())).into_iter().flatten() {
            match out.get(tool) {
                Some((v, other)) if v != version => return Err(format!("{} needs {tool} {version}, and {other} needs {v}: one list cannot have both", p.name)),
                _ => {
                    out.insert(tool.clone(), (version.clone(), p.name.clone()));
                }
            }
        }
    }
    Ok(out)
}

fn exact<'a>(shelf: &'a Shelf, tool: &str, version: &str, platform: &str) -> Result<&'a Item, String> {
    shelf.items.iter().find(|i| i.kind == Kind::Tool && i.name == tool && i.version == version).ok_or_else(|| format!("{platform} needs {tool} {version}, and the indexes have no build of it for this computer"))
}

fn add(room: &Room, list: &Path, text: &str, index: &[String], items: &[Item], names: &[&str], yes: bool) -> Result<(String, i32), String> {
    let shelf = shelf(room, index)?;
    let (mut t, mut now) = (String::new(), items.to_vec());
    for n in names {
        let (name, version) = n.split_once('@').map_or((*n, None), |(a, b)| (a, Some(b)));
        let found = match version {
            Some(v) => shelf.items.iter().find(|i| i.name == name && i.version == v),
            None => newest(&shelf, None, name, None),
        };
        let found = found.ok_or_else(|| format!("the indexes have no {n} for this computer: kernel-cli toolbox search shows what they have"))?;
        match now.iter().find(|i| i.name == name) {
            Some(i) if i.kind == found.kind && (version.is_none() || i.version == found.version) => t += &format!("{name}: {} is in the list already\n", i.version),
            Some(i) => return Err(format!("{LIST} has {name} {} already: take its line out first", i.version)),
            None => {
                t += &format!("{name}: {} is added\n", found.version);
                now.push(found.clone());
            }
        }
    }
    for (tool, (version, platform)) in tied(&shelf, &now)? {
        match now.iter().find(|i| i.name == tool) {
            Some(i) if i.version == version => {}
            Some(i) => return Err(format!("{platform} needs {tool} {version}, and the list has {}", i.version)),
            None => {
                t += &format!("{tool}: {version} is added, since {platform} needs it\n");
                now.push(exact(&shelf, &tool, &version, &platform)?.clone());
            }
        }
    }
    change(room, list, text, items, &now, t, yes)
}

fn update(room: &Room, list: &Path, text: &str, index: &[String], items: &[Item], names: &[&str], yes: bool) -> Result<(String, i32), String> {
    let shelf = shelf(room, index)?;
    if let Some(n) = names.iter().find(|n| !items.iter().any(|i| i.name == **n)) {
        return Err(format!("{LIST} has no {n}"));
    }
    let meant = |i: &Item| names.is_empty() || names.contains(&i.name.as_str());
    let (mut t, mut now) = (String::new(), items.to_vec());
    let newer = |i: &mut Item, t: &mut String| match newest(&shelf, Some(i.kind), &i.name, Some(&i.version)) {
        Some(k) => {
            *t += &format!("{}: {} -> {}\n", i.name, i.version, k.version);
            *i = k.clone();
        }
        None => *t += &format!("{}: {} is the newest that the index has\n", i.name, i.version),
    };
    // The platforms first: they say which versions of their tools they are made for.
    for i in now.iter_mut().filter(|i| i.kind == Kind::Platform && meant(i)) {
        newer(i, &mut t);
    }
    let mut tied = tied(&shelf, &now)?;
    for i in now.iter_mut().filter(|i| i.kind != Kind::Platform) {
        match tied.remove(&i.name) {
            Some((version, platform)) if i.version != version => {
                if meant(i) || names.contains(&platform.as_str()) {
                    t += &format!("{}: {} -> {version}, which {platform} needs\n", i.name, i.version);
                    *i = exact(&shelf, &i.name, &version, &platform)?.clone();
                }
            }
            Some((_, platform)) if meant(i) => t += &format!("{}: {} is what {platform} needs\n", i.name, i.version),
            Some(_) => {}
            None if meant(i) => newer(i, &mut t),
            None => {}
        }
    }
    for (tool, (version, platform)) in tied {
        if names.is_empty() || names.contains(&platform.as_str()) {
            t += &format!("{tool}: {version} is added, since {platform} needs it\n");
            now.push(exact(&shelf, &tool, &version, &platform)?.clone());
        }
    }
    change(room, list, text, items, &now, t, yes)
}

/// Fetches what is new in a list, and writes the list when all of it is here, so it never names what could not be had.
fn change(room: &Room, list: &Path, text: &str, items: &[Item], now: &[Item], mut t: String, yes: bool) -> Result<(String, i32), String> {
    let wanted: Vec<Item> = now.iter().filter(|i| !items.contains(i)).cloned().collect();
    if wanted.is_empty() {
        return Ok((t, 0));
    }
    if !yes {
        return Ok((format!("{t}Not checked: nothing was changed. Add --yes to write the list and fetch them\n"), 5));
    }
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    for i in &wanted {
        let same = |l: &String| {
            let mut w = l.split_whitespace();
            w.next() == Some(i.kind.word()) && w.next() == Some(i.name.as_str())
        };
        match lines.iter().position(same) {
            Some(n) => lines[n] = i.line(),
            None => lines.push(i.line()),
        }
    }
    let (said, code) = install(room, &wanted, false, true)?;
    t += &said;
    if code != 0 {
        return Ok((format!("{t}The list was not changed\n"), code));
    }
    crate::sheet::replace(list, (lines.join("\n") + "\n").as_bytes())?;
    Ok((format!("{t}Written: {LIST}\n"), 0))
}

fn remove(room: &Room, i: &Item, yes: bool) -> Result<(String, i32), String> {
    let at = room.place(i);
    match room.here(i)? {
        Here::No => return Ok((format!("{} {} is not here\n", i.name, i.version), 0)),
        Here::Changed | Here::Foreign => return Ok((format!("FAIL        {} was changed in the project or is not from toolbox: it is not deleted\n", at.display()), 3)),
        _ => {}
    }
    if !yes {
        return Ok((format!("Not checked: {} would be deleted{}. Add --yes\n", at.display(), if i.lib() { "" } else { "; other projects with this version need it too" }), 5));
    }
    std::fs::remove_dir_all(&at).map_err(|e| format!("{}: {e}", at.display()))?;
    if i.lib() {
        std::fs::remove_file(room.note(&i.name)).map_err(|e| e.to_string())?;
    }
    Ok((format!("Deleted: {}. Its line in {LIST} is still there\n", at.display()), 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool of another project, whose sum begins with the same 12 digits, is not taken for the one that is meant.
    #[test]
    fn two_archives_never_share_a_folder() {
        let room = Room { root: "p".into(), tools: "t".into() };
        let item = |end: char| Item { kind: Kind::Tool, name: "gcc".into(), version: "1".into(), from: "https://x/a".into(), sum: format!("{}{}", "0".repeat(12), end.to_string().repeat(52)), bin: None };
        assert_ne!(room.place(&item('1')), room.place(&item('2')));
    }

    #[test]
    fn an_address_on_another_computer_is_refused() {
        assert!(address("file:///srv/tools/a.zip").is_ok() && address("https://x.example/a.zip").is_ok());
        for a in ["file:////host/share/a.zip", "file:///\\\\host\\share", "file://host/share", "http://x.example/a.zip"] {
            assert!(address(a).is_err(), "{a}");
        }
    }

    #[test]
    fn a_build_for_another_computer_is_not_taken() {
        assert_eq!([fits("x86_64-pc-linux-gnu", "linux", "x86_64"), fits("aarch64-linux-gnu", "linux", "x86_64"), fits("i686-linux-gnu", "linux", "x86_64"), fits("x86_64-apple-darwin", "linux", "x86_64")], [2, 0, 0, 0]);
        assert_eq!([fits("arm64-apple-darwin", "macos", "aarch64"), fits("x86_64-apple-darwin14", "macos", "aarch64"), fits("i386-apple-darwin11", "macos", "aarch64")], [2, 1, 0]);
        assert_eq!([fits("x86_64-mingw32", "windows", "x86_64"), fits("i686-mingw32", "windows", "x86_64"), fits("arm-linux-gnueabihf", "windows", "x86_64")], [2, 1, 0]);
    }
}

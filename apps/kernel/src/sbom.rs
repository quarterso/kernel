//! A software bill of materials of a C firmware, from what was really linked (row 129):
//! `kernel-cli sbom --map MAP --repo FOLDER [--faults FAULTS.csv] [--out SBOM.json]`.
//!
//! The linker's map names every archive and object that put bytes into the program. Archives are components; objects in a
//! folder of third-party code are components of that folder. A version is read from the folder (library.json,
//! library.properties, idf_component.yml), its git submodule commit, or the GCC path of a toolchain library. CycloneDX 1.5
//! JSON is written. Known vulnerabilities come from the NVD with `--nvd` (`nvd.rs`), or with `--faults` from a list that the
//! person brings, `component,versions,id,note`. `versions` is `all` or bounds such as `>=1.0 <1.2.13`; the id `none` says
//! that these versions were looked up and nothing is listed. A component with no row, or no version, is Not checked.
//!
//! The version in a folder is only what the folder says. `--elf` and `--marks MARKS.csv` tie it to the code that was linked:
//! `component,text`, where text is what the library itself carries, with `{version}` for its version, such as
//! `zlib,deflate {version} Copyright`. The text is looked for in the bytes that the chip is loaded with. The version found
//! there is the one that counts; one that the folder does not say is a FAIL. Without a mark a component is not passed.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::field::{self, Line, Out, answer, verdict};
use crate::sheet;

pub const USAGE: &str = "kernel-cli sbom --map FIRMWARE.map --repo FOLDER [--nvd FOLDER --cpes CPES.csv [--online] | --faults FAULTS.csv] [--elf FIRMWARE.elf --marks MARKS.csv] [--out SBOM.json] [--json]\n\n  --nvd       known vulnerabilities from the National Vulnerability Database. --online asks it, which tells it the products in CPES.csv, and keeps its answers in FOLDER; without it the answers in FOLDER are read\n  CPES.csv    component,cpe. cpe: part, vendor and product as the NVD names them, such as a:zlib:zlib\n  FAULTS.csv  component,versions,id,note. versions: all, or bounds such as >=1.0 <1.2.13. id none: looked up, nothing listed\n  MARKS.csv   component,text. text: what the library carries, with {version}, such as deflate {version} Copyright\n\nExit 0 every component has a version that the program carries and nothing that is known applies to it; 3 a listed id applies; 5 something is not known (always without --nvd or --faults); 2 bad input.";

/// A version as numbers, each with the letter after it: "1.1.1k" is 1, 1, 1k. Anything else, such as a commit or "rc1",
/// cannot be put in order and is None.
pub(crate) type Version = Vec<(u64, String)>;

pub(crate) fn version_parts(v: &str) -> Option<Version> {
    let v = v.trim();
    let v = v.strip_prefix(['v', 'V']).unwrap_or(v);
    v.split('.')
        .map(|p| {
            let n = p.len() - p.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let (number, letters) = p.split_at(n);
            let one = letters.len() <= 1 || letters.len() == 2 && letters.starts_with('z');
            (one && letters.bytes().all(|b| b.is_ascii_lowercase())).then_some(())?;
            Some((number.parse::<u64>().ok()?, letters.to_string()))
        })
        .collect()
}

pub(crate) fn order(a: &Version, b: &Version) -> Ordering {
    let zero = (0, String::new());
    (0..a.len().max(b.len())).map(|i| a.get(i).unwrap_or(&zero).cmp(b.get(i).unwrap_or(&zero))).find(|o| o.is_ne()).unwrap_or(Ordering::Equal)
}

/// The bounds of a `versions` cell, all of which must hold. `all` has none.
fn bounds(cell: &str) -> Option<Vec<(&str, Version)>> {
    if cell.eq_ignore_ascii_case("all") {
        return Some(vec![]);
    }
    let out: Option<Vec<(&str, Version)>> = cell
        .split_whitespace()
        .map(|t| {
            let at = t.len() - t.trim_start_matches(['<', '>', '=']).len();
            let (op, v) = t.split_at(at);
            matches!(op, "" | "=" | "<" | "<=" | ">" | ">=").then_some(())?;
            Some((op, version_parts(v)?))
        })
        .collect();
    out.filter(|b| !b.is_empty())
}

fn inside(v: &Version, b: &[(&str, Version)]) -> bool {
    b.iter().all(|(op, w)| {
        let o = order(v, w);
        match *op {
            "<" => o.is_lt(),
            "<=" => o.is_le(),
            ">" => o.is_gt(),
            ">=" => o.is_ge(),
            _ => o.is_eq(),
        }
    })
}

/// The versions that stand in the program where the text has `{version}`.
fn carried(program: &[u8], text: &str) -> Vec<String> {
    let Some((before, after)) = text.split_once("{version}") else { return vec![] };
    let mut out: Vec<String> = vec![];
    for at in memchr::memmem::find_iter(program, before.as_bytes()) {
        let rest = &program[at + before.len()..];
        let n = rest.iter().take(40).take_while(|c| c.is_ascii_alphanumeric() || matches!(**c, b'.' | b'-' | b'_' | b'+')).count();
        // "1.2.13." at the end of a sentence is 1.2.13.
        let v = String::from_utf8_lossy(&rest[..n]).trim_end_matches('.').to_string();
        if v.starts_with(|c: char| c.is_ascii_digit() || c == 'v' || c == 'V') && rest[v.len()..].starts_with(after.as_bytes()) && !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// What the chip is loaded with, each part followed by a zero so that no text goes over an edge, and whether this ELF is the
/// program of the map.
fn loaded(path: &str, map: &quarter_elf_size::Map) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let elf = quarter_elf_size::Elf::read(&bytes).map_err(|e| format!("{path}: {e}"))?;
    let same = |s: &&quarter_elf_size::OutSection| elf.sections.iter().any(|e| e.name == s.name && e.address == s.address && e.size == s.size);
    let code: Vec<_> = map.sections.iter().filter(|s| s.size > 0 && matches!(s.name.as_str(), ".text" | ".rodata" | ".flash.text" | ".flash.rodata" | "text" | "rodata")).collect();
    if code.is_empty() || !code.iter().all(|s| same(s)) {
        return Err(format!("{path} is not the program of this map: its code has another place or size"));
    }
    let mut out = vec![];
    for s in &elf.segments {
        let part = usize::try_from(s.offset).ok().and_then(|a| bytes.get(a..a.checked_add(usize::try_from(s.stored).ok()?)?)).ok_or_else(|| format!("{path} is cut off"))?;
        out.extend_from_slice(part);
        out.push(0);
    }
    Ok(out)
}

/// The answers for one component against the rows of the list that name it.
fn judge(name: &str, version: Option<&str>, commit: bool, list: &sheet::Sheet) -> Vec<Line> {
    let mine: Vec<&sheet::Row> = list.rows.iter().filter(|r| list.get(r, "component").eq_ignore_ascii_case(name)).collect();
    let shown = version.unwrap_or("unknown");
    if mine.is_empty() {
        return vec![Line::open(name, format!("linked, version {shown}: no row for it in the faults file, so it was not looked up"))];
    }
    let number = version.filter(|_| !commit).and_then(version_parts);
    let (mut out, mut none) = (vec![], false);
    for r in mine {
        let (cell, id) = (list.get(r, "versions"), list.get(r, "id"));
        let Some(b) = bounds(cell) else { continue };
        let applies = b.is_empty() || number.as_ref().is_some_and(|v| inside(v, &b));
        if !applies {
            continue;
        }
        if id.eq_ignore_ascii_case("none") {
            none = true;
        } else {
            let note = list.get(r, "note");
            out.push(Line::new(verdict(&format!("{name} {id}"), None, format!("version {shown} is in the listed versions \"{cell}\""), None, None, "", answer(false)), note));
        }
    }
    if out.is_empty() {
        out.push(match (&number, none) {
            (None, _) => Line::open(name, format!("version {shown} cannot be compared with the listed versions")),
            (Some(_), true) => Line::new(verdict(name, None, format!("linked, version {shown}: looked up, nothing listed"), None, None, "", answer(true)), ""),
            (Some(_), false) => Line::open(name, format!("the rows for it do not say that version {shown} was looked up")),
        });
    }
    out
}

const HOLDERS: [&str; 10] = ["third_party", "third-party", "vendor", "external", "components", "managed_components", "lib", "libs", "deps", "Middlewares"];
const TOOLCHAIN: [&str; 8] = ["c", "c_nano", "m", "gcc", "g", "g_nano", "stdc++", "nosys"];

fn folders(repo: &Path) -> Vec<PathBuf> {
    let under = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir());
    let mut out: Vec<PathBuf> = HOLDERS.iter().flat_map(|h| under(repo.join(h))).collect();
    out.extend(under(repo.join(".pio/libdeps")).flat_map(&under));
    out
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["map", "repo", "faults", "elf", "marks", "out", "nvd", "cpes"], &["json", "online"], USAGE)?;
    o.files(0, USAGE)?;
    let repo = Path::new(o.need("repo", USAGE)?);
    if !repo.is_dir() {
        return Err(format!("{} is not a folder", repo.display()));
    }
    let map = quarter_elf_size::Map::open(Path::new(o.need("map", USAGE)?))?;
    if map.pieces.is_empty() {
        return Err("the map names no piece of any file: it cannot say what was linked".into());
    }
    let faults = o.one("faults")?.map(|p| sheet::read(p, &["component", "versions", "id"], &["note"])).transpose()?;
    for f in &faults {
        if let Some(r) = f.rows.iter().find(|r| bounds(f.get(r, "versions")).is_none() || f.get(r, "id").is_empty() || f.get(r, "component").is_empty()) {
            return Err(format!("{}: line {}: write a component, an id, and versions as all or as bounds such as >=1.0 <1.2.13", f.name, r.line));
        }
    }
    let mut nvd = match (o.one("nvd")?, o.one("cpes")?) {
        (None, None) if !o.flag("online") => None,
        (Some(folder), Some(names)) if faults.is_none() => Some(crate::nvd::Nvd::open(folder, names, o.flag("online"))?),
        (Some(_), Some(_)) => return Err("give --nvd or --faults, one of them".into()),
        _ => return Err("--nvd and --cpes go together, and --online belongs to them".into()),
    };
    let marks = match (o.one("elf")?, o.one("marks")?) {
        (None, None) => None,
        (Some(elf), Some(marks)) if faults.is_some() || nvd.is_some() => Some((loaded(elf, &map)?, sheet::read(marks, &["component", "text"], &[])?)),
        _ => return Err("--elf and --marks go together, with --nvd or --faults".into()),
    };
    if let Some((_, m)) = &marks {
        if let Some(r) = m.rows.iter().find(|r| m.get(r, "text").split_once("{version}").is_none_or(|(a, _)| a.len() < 3) || m.get(r, "component").is_empty()) {
            return Err(format!("{}: line {}: write a component, and a text with {{version}} behind at least 3 signs", m.name, r.line));
        }
    }
    let linked: BTreeSet<&str> = map.pieces.iter().filter_map(|p| map.files.get(p.file)).map(String::as_str).collect();
    let dirs = folders(repo);
    let matching = |name: &str| dirs.iter().filter(|d| d.file_name().is_some_and(|f| f.to_string_lossy().trim_start_matches("lib").eq_ignore_ascii_case(name.trim_start_matches("lib")))).collect::<Vec<_>>();
    // name -> each place it was linked from: an archive, or a folder of objects
    let mut parts: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut own = 0usize;
    for f in &linked {
        let path = f.split_once(".a(").map_or_else(|| (*f).to_string(), |(a, _)| format!("{a}.a"));
        if path.ends_with(".a") {
            let file = path.rsplit(['/', '\\']).next().unwrap_or(&path);
            let name = file.strip_prefix("lib").unwrap_or(file).trim_end_matches(".a").to_string();
            parts.entry(name).or_default().insert(path.clone());
        } else {
            let segments: Vec<&str> = path.split(['/', '\\']).collect();
            match segments.iter().position(|s| HOLDERS.contains(s)).filter(|i| segments.get(i + 1).is_some_and(|s| !s.ends_with(".o") && !s.ends_with(".obj"))) {
                Some(i) => {
                    parts.entry(segments[i + 1].to_string()).or_default().insert(segments[..=i + 1].join("/"));
                }
                None => own += 1,
            }
        }
    }
    let submodules = quarter_engine::git::reads(repo).text(&["ls-files", "-s"]).unwrap_or_default();
    let (mut lines, mut components) = (vec![], vec![]);
    let top = std::path::absolute(repo).map_err(|e| e.to_string())?;
    for (name, places) in &parts {
        // Two places may hold two versions, and one answer would speak for both.
        let Some(place) = places.first().filter(|_| places.len() == 1) else {
            let all = places.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
            lines.push(Line::open(name, format!("linked from {} places ({all}), which may be different versions", places.len())));
            if let Some(f) = &faults {
                lines.extend(judge(name, None, false, f).into_iter().filter(|l| l.v.answer == quarter_report::Answer::Crossed));
            }
            components.push(json!({"type": "library", "name": name}));
            continue;
        };
        let at = Path::new(place);
        let toolchain = TOOLCHAIN.contains(&name.as_str()).then(|| place.split(['/', '\\']).skip_while(|s| *s != "gcc").nth(2).filter(|v| v.starts_with(|c: char| c.is_ascii_digit())).map(str::to_string)).flatten();
        // A library from outside the project is not the copy in a folder of the project that has its name.
        let outside = at.is_absolute() && !at.starts_with(&top);
        let same: Vec<&PathBuf> = if outside { vec![] } else { matching(name) };
        let own_folder = if place.ends_with(".a") { at.parent() } else { Some(at) };
        let dir: Option<&PathBuf> = same
            .iter()
            .copied()
            .find(|d| d.strip_prefix(repo).is_ok_and(|rel| own_folder.is_some_and(|p| p.ends_with(rel))))
            // A path that climbs out with `..` may leave the project: only its own folder may answer for it.
            .or_else(|| same.first().copied().filter(|_| same.len() == 1 && !at.components().any(|c| c == std::path::Component::ParentDir)));
        let commit = dir.and_then(|d| d.strip_prefix(repo).ok()).and_then(|rel| {
            let rel = rel.to_string_lossy().replace('\\', "/");
            submodules.lines().find_map(|l| l.strip_prefix("160000 ").filter(|_| l.ends_with(&format!("\t{rel}"))).and_then(|r| r.split(' ').next()).map(str::to_string))
        });
        // Several folders of the name and none of them the linked one: a version only when every one says the same.
        let written = match dir {
            Some(d) => crate::soup::version_in(d),
            None if at.components().any(|c| c == std::path::Component::ParentDir) => None,
            None => same.first().and_then(|d| crate::soup::version_in(d)).filter(|v| same.iter().all(|d| crate::soup::version_in(d).as_ref() == Some(v))),
        };
        let from_commit = written.is_none() && commit.is_some();
        // A toolchain's library is of the version whose folder it was linked from: the map says so itself.
        let by_path = written.is_none() && commit.is_none() && toolchain.is_some();
        let mut version = written.or(commit).or(toolchain);
        if let (Some((program, m)), false) = (&marks, by_path) {
            let mine: Vec<&str> = m.rows.iter().filter(|r| m.get(r, "component").eq_ignore_ascii_case(name)).map(|r| m.get(r, "text")).collect();
            let mut seen: Vec<String> = mine.iter().flat_map(|t| carried(program, t)).collect();
            seen.sort();
            seen.dedup();
            let plain = |v: &str| v.trim_start_matches(['v', 'V']).to_string();
            match seen.as_slice() {
                [one] => {
                    let said = version.as_deref().filter(|_| !from_commit);
                    if let Some(s) = said.filter(|s| plain(s) != plain(one)) {
                        lines.push(Line::new(verdict(&format!("{name} in the program"), None, format!("the program carries {one}, the folder says {s}"), None, None, "", answer(false)), "it was not built from the folder as it is now"));
                    }
                    version = Some(one.clone());
                }
                [] if mine.is_empty() => lines.push(Line::open(&format!("{name} in the program"), "no row in the marks file: its version is only what the folder says")),
                [] => lines.push(Line::open(&format!("{name} in the program"), "the program does not carry its text: its version is only what the folder says")),
                many => {
                    lines.push(Line::open(&format!("{name} in the program"), format!("the program carries more than one version: {}", many.join(", "))));
                }
            }
        }
        let mut c = json!({"type": "library", "name": name});
        if let Some(v) = &version {
            c["version"] = json!(v);
        }
        let by_commit = from_commit && version.as_ref().is_some_and(|v| v.len() >= 40);
        if let Some(n) = &mut nvd {
            lines.extend(n.judge(name, version.as_deref().filter(|_| !by_commit)));
            components.push(c);
            continue;
        }
        match (&faults, &version) {
            (Some(f), v) => lines.extend(judge(name, v.as_deref(), by_commit, f)),
            (None, Some(v)) => lines.push(Line::new(verdict(name, None, format!("linked, version {v}"), None, None, "", answer(true)), "")),
            (None, None) => lines.push(Line::open(name, "linked, and no version is written where Kernel looks")),
        }
        components.push(c);
    }
    // The file that was brought, for a name in it that is spelt wrong.
    match nvd.as_ref().map(|n| &n.names).or(faults.as_ref()) {
        None => lines.push(Line::open("Known vulnerabilities", "not looked up: give --nvd or --faults, or give the list to your vulnerability scanner")),
        Some(f) => {
            if marks.is_none() && !parts.is_empty() {
                lines.push(Line::open("Versions in the program", "each version is what a folder says: give --elf and --marks to hold it against the code that was linked"));
            }
            if parts.is_empty() {
                lines.push(Line::open("Components", "no third-party component was found in the map"));
            }
            let strange: BTreeSet<&str> = f.rows.iter().map(|r| f.get(r, "component")).filter(|c| !parts.keys().any(|p| p.eq_ignore_ascii_case(c))).collect();
            for c in strange {
                lines.push(Line::open(&format!("Rows for {c}"), "no component of that name was linked. Check the spelling"));
            }
        }
    }
    let mut head = vec![];
    if let Some(out) = o.one("out")? {
        let doc: Value = json!({"bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1, "components": components});
        sheet::write_new(Path::new(out), format!("{doc:#}\n").as_bytes())?;
        head.push(format!("The bill of materials is in {out}."));
    }
    let out = Out { title: "Software bill of materials from the linker map".into(), head, facts: vec![("components".into(), parts.len().to_string()), ("files of your own".into(), own.to_string())], lines, notes: vec!["what was compiled into your own folders from copied code is counted as your own".into(), "without a mark a version is what the library's folder says, not read from the linked code".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

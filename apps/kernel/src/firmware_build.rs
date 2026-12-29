//! `kernel-cli build [--repo FOLDER] [--board NAME] [--toolchain FILE]` (row 16): opens a CMake, Zephyr (West) or ESP-IDF
//! project, says what it is and for which board it will be built, builds it with the project's own tool, and names the ELF that
//! came out of it: for which processor, how large, and whether this run made it.
//!
//! Without `--yes` nothing runs: the lines are shown. With it the folder has to be trusted, as in the window. The tools are
//! looked for outside of the project. A build that ends well and leaves no ELF is not passed.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use object::Object;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli build [--repo FOLDER] [--board NAME] [--toolchain FILE] [--yes] [--json]\n\n  --board      Zephyr: the board, such as nrf52840dk/nrf52840. ESP-IDF: the chip, such as esp32s3. Not needed when the project was built for it before\n  --toolchain  CMake: the toolchain file, when the project has more than one\n  --yes        run the build. Only in a folder trusted in the window; without it the lines are shown\n\nExit 0 built, 3 the build failed, 5 not built or no program came out, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    West,
    Idf,
    Cmake,
}

/// CMake code without its remarks.
fn code(text: &str) -> String {
    text.lines().map(|l| l.split('#').next().unwrap_or_default()).collect::<Vec<_>>().join("\n")
}

fn kind(root: &Path) -> Result<Kind, String> {
    let at = root.join("CMakeLists.txt");
    if !at.is_file() {
        return Err(format!("{} has no CMakeLists.txt, so it is no CMake, Zephyr or ESP-IDF project", root.display()));
    }
    let text = code(&field::read_text(&at.to_string_lossy())?);
    Ok(if text.contains("find_package(Zephyr") {
        Kind::West
    } else if text.contains("/tools/cmake/project.cmake") {
        Kind::Idf
    } else {
        Kind::Cmake
    })
}

fn value(file: &Path, keys: &[&str]) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    keys.iter().find_map(|k| text.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().trim_matches('"').to_string())).filter(|v| !v.is_empty())
}

/// The toolchain file that CMake's build folder was set up with. The outer None: it was not set up yet.
fn set_up(root: &Path) -> Option<Option<String>> {
    let text = std::fs::read_to_string(root.join("build/CMakeCache.txt")).ok()?;
    Some(text.lines().find_map(|l| l.strip_prefix("CMAKE_TOOLCHAIN_FILE:")?.split_once('=')).map(|x| x.1.trim().to_string()).filter(|t| !t.is_empty()))
}

/// The names of a project's board files: `boards/NAME.overlay` and `NAME.conf`.
fn boards(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(root.join("boards"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "overlay" || e == "conf"))
        .filter_map(|p| Some(p.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The files that set up another compiler: they name a system that is built for.
fn toolchains(root: &Path) -> Vec<String> {
    let mut out = vec![];
    for folder in ["", "cmake", "toolchain", "toolchains"] {
        for e in std::fs::read_dir(root.join(folder)).into_iter().flatten().flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "cmake") && std::fs::read_to_string(&p).is_ok_and(|t| code(&t).contains("CMAKE_SYSTEM_NAME")) {
                let name = e.file_name().to_string_lossy().into_owned();
                out.push(if folder.is_empty() { name } else { format!("{folder}/{name}") });
            }
        }
    }
    out.sort();
    out
}

fn plain(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-./@".contains(&b)) && !s.contains("..")
}

/// Every linked program under the build folder. CMake's own trials are left out.
fn programs(folder: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let (p, Ok(t)) = (e.path(), e.file_type()) else { continue };
        if t.is_dir() && depth < 8 && e.file_name() != "CMakeFiles" {
            programs(&p, depth + 1, out);
        } else if t.is_file() {
            let mut head = [0u8; 18];
            let read = std::fs::File::open(&p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
            // An ELF of the kind "executable" or "shared", as a program for this computer is.
            if read.is_ok() && head.starts_with(b"\x7fELF") && matches!(head[16], 2 | 3) && !p.to_string_lossy().contains(".so") {
                out.push(p);
            }
        }
    }
}

struct Plan {
    /// For what it is built, in words.
    target: String,
    lines: Vec<Vec<String>>,
    /// The program that the tool says it makes. None: it is looked for.
    elf: Option<PathBuf>,
}

fn words(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

/// What is to be run, or why that is not known.
fn plan(root: &Path, kind: Kind, board: Option<&str>, toolchain: Option<&str>) -> Result<Result<Plan, String>, String> {
    if let Some(b) = board.filter(|b| !plain(b)) {
        return Err(format!("--board {b} is no name of a board"));
    }
    if toolchain.is_some() && kind != Kind::Cmake {
        return Err("--toolchain is for a plain CMake project".into());
    }
    Ok(match kind {
        Kind::West => {
            let before = value(&root.join("build/CMakeCache.txt"), &["CACHED_BOARD:STRING=", "BOARD:STRING="]);
            let known = boards(root);
            let Some(b) = board.map(String::from).or(before) else {
                return Ok(Err(format!("no board is chosen yet: give --board. {}", if known.is_empty() { "The project names none itself".to_string() } else { format!("The project has files for {}", known.join(", ")) })));
            };
            // West makes the build folder anew by itself when the board is another one.
            Ok(Plan { target: format!("board {b}"), lines: vec![words(&["west", "build", "--pristine", "auto", "--build-dir", "build", "--board", &b, "."])], elf: Some(root.join("build/zephyr/zephyr.elf")) })
        }
        Kind::Idf => {
            let key = ["CONFIG_IDF_TARGET="];
            let now = value(&root.join("sdkconfig"), &key);
            let asked = value(&root.join("sdkconfig.defaults"), &key);
            // Without a word anywhere ESP-IDF builds for the esp32.
            let chip = board.map(String::from).or(now.clone()).or(asked).unwrap_or_else(|| "esp32".into());
            let mut lines = vec![];
            if now.as_ref().is_some_and(|n| *n != chip) || now.is_none() && board.is_some() {
                lines.push(words(&["idf.py", "set-target", &chip]));
            }
            lines.push(words(&["idf.py", "build"]));
            Ok(Plan { target: format!("chip {chip}"), lines, elf: None })
        }
        Kind::Cmake => {
            if board.is_some() {
                return Err("--board is for Zephyr and ESP-IDF. The presets of a CMake project are chosen with kernel-cli boards".into());
            }
            let known = toolchains(root);
            let file = match (toolchain, known.as_slice()) {
                (Some(t), _) if !plain(t) || !root.join(t).is_file() => return Err(format!("--toolchain {t} is no file of the project")),
                (Some(t), _) => Some(t.to_string()),
                (None, []) => None,
                (None, [one]) => Some(one.clone()),
                (None, _) => return Ok(Err(format!("the project has more than one toolchain file ({}): give --toolchain", known.join(", ")))),
            };
            // CMake keeps the compiler of the first time, whatever it is told later.
            let before = set_up(root);
            let real = |t: &str| crate::place::real(root.join("build").join(t)).ok();
            if let (Some(was), Some(f)) = (&before, &file) {
                if was.as_deref().and_then(real) != crate::place::real(root.join(f)).ok() {
                    return Ok(Err(format!("the build folder was set up with {}, and CMake keeps that compiler: move the folder build away to build with {f}", was.as_deref().unwrap_or("no toolchain file"))));
                }
            }
            let kept = before.flatten();
            let mut first = words(&["cmake", "-S", ".", "-B", "build"]);
            first.extend(file.iter().map(|f| format!("-DCMAKE_TOOLCHAIN_FILE={}", root.join(f).display())));
            Ok(Plan { target: file.or(kept).map_or_else(|| "this computer: the project has no toolchain file".into(), |f| format!("the chip that {f} sets up")), lines: vec![first, words(&["cmake", "--build", "build"])], elf: None })
        }
    })
}

/// The program that ESP-IDF says it has built.
fn described(root: &Path) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("build/project_description.json")).ok()?).ok()?;
    let name = v["app_elf"].as_str().filter(|n| plain(n))?;
    Some(root.join("build").join(name))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "board", "toolchain"], &["yes", "json"], USAGE)?;
    o.files(0, USAGE)?;
    let root = std::path::absolute(o.one("repo")?.unwrap_or(".")).and_then(crate::place::real).map_err(|e| e.to_string())?;
    let kind = kind(&root)?;
    let what = match kind {
        Kind::West => "Zephyr, built with west",
        Kind::Idf => "ESP-IDF, built with idf.py",
        Kind::Cmake => "CMake",
    };
    let mut out = Out { title: "Build".into(), head: vec![], facts: vec![("Project".into(), what.into())], lines: vec![], notes: vec![], differs: false };
    let plan = match plan(&root, kind, o.one("board")?, o.one("toolchain")?)? {
        Ok(p) => p,
        Err(why) => {
            out.lines.push(Line::open("The build", why));
            return Ok(field::finish(&out, o.flag("json")));
        }
    };
    out.facts.push(("Built for".into(), plan.target.clone()));
    for l in &plan.lines {
        out.facts.push(("Line".into(), l.join(" ")));
    }
    if !o.flag("yes") {
        out.lines.push(Line::open("The build", "nothing was run: add --yes to build"));
        return Ok(field::finish(&out, o.flag("json")));
    }
    crate::run_task::trusted(&root)?;
    let mut old = vec![];
    programs(&root.join("build"), 0, &mut old);
    let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    let old: Vec<(PathBuf, Option<SystemTime>)> = old.into_iter().map(|p| (time(&p), p)).map(|(t, p)| (p, t)).collect();
    for l in &plan.lines {
        let program = crate::tools::absolute(&l[0])?;
        // What the tool prints goes to the person, and not between the lines of the answer.
        let o = Command::new(&program).args(&l[1..]).current_dir(&root).stdin(std::process::Stdio::null()).output().map_err(|e| format!("{program} could not start: {e}"))?;
        eprint!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        if !o.status.success() {
            let said = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            let first = said.lines().map(str::trim).find(|l| l.contains("error:") || l.contains("Error") || l.contains("ERROR")).unwrap_or("it named no error").to_string();
            out.lines.push(Line::new(verdict("The build", None, format!("{} ended with {}", l.join(" "), o.status), None, None, "", answer(false)), first));
            return Ok(field::finish(&out, args.iter().any(|a| a == "--json")));
        }
    }
    let mut found = vec![];
    match plan.elf.clone().or_else(|| if kind == Kind::Idf { described(&root) } else { None }) {
        Some(p) => found.extend(p.is_file().then_some(p)),
        None => programs(&root.join("build"), 0, &mut found),
    }
    found.sort();
    if found.is_empty() {
        out.lines.push(Line::open("The program", "the build ended well, and no ELF was found in its build folder"));
    }
    let made = |p: &Path| old.iter().find(|x| x.0 == *p).is_none_or(|x| x.1 != time(p));
    let some = found.iter().any(|p| made(p));
    for p in &found {
        let name = crate::place::shown(p.strip_prefix(&root).unwrap_or(p));
        let bytes = std::fs::read(p).map_err(|e| format!("{name}: {e}"))?;
        match object::File::parse(&*bytes) {
            // One that was left there under an old name looks the same as one that had not to be built again.
            Ok(f) if some && !made(p) => out.lines.push(Line::open("The program", format!("{name}, for {:?}, is from before: this build made another one, and whether this one still belongs to the project is not known", f.architecture()))),
            Ok(f) => {
                let new = made(p);
                out.lines.push(Line::new(verdict("The program", None, format!("{name}, for {:?}", f.architecture()), None, None, "", answer(true)), if new { "made by this build" } else { "it was up to date: this build did not write it" }));
            }
            Err(e) => out.lines.push(Line::open("The program", format!("{name} cannot be read as an ELF: {e}"))),
        }
    }
    out.notes.push("That it builds says nothing of whether it does the right thing. kernel-cli memory shows what it needs of the chip.".into());
    Ok(field::finish(&out, o.flag("json")))
}

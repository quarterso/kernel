//! Formatting by the program that a language already has: rustfmt, ruff, prettier, gofmt, clang-format and others. Each
//! gets the text on its input and gives it back; no file is touched. The project's own rules are followed, because the
//! program runs in the folder of the file.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::tools::which;

/// A program, what it is called with, and the endings of the files it formats. `FILE` stands for the path of the file.
struct Way {
    program: &'static str,
    args: &'static [&'static str],
    ends: &'static [&'static str],
    /// How to get it.
    get: &'static str,
}

const fn way(program: &'static str, args: &'static [&'static str], ends: &'static [&'static str], get: &'static str) -> Way {
    Way { program, args, ends, get }
}

/// The first one that is here is taken, so the usual one of each language stands first.
const WAYS: &[Way] = &[
    way("rustfmt", &["--emit", "stdout", "--quiet"], &["rs"], "rustup component add rustfmt"),
    way("ruff", &["format", "--stdin-filename", "FILE", "-"], &["py", "pyi"], "uv tool install ruff"),
    way("black", &["--quiet", "--stdin-filename", "FILE", "-"], &["py", "pyi"], "uv tool install black"),
    way("prettier", &["--stdin-filepath", "FILE"], &["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "json", "jsonc", "css", "scss", "less", "html", "vue", "svelte", "md", "mdx", "yaml", "yml", "graphql"], "npm install --global prettier"),
    way("biome", &["format", "--stdin-file-path=FILE"], &["js", "jsx", "mjs", "cjs", "ts", "tsx", "json", "jsonc", "css"], "npm install --global @biomejs/biome"),
    way("gofmt", &[], &["go"], "It comes with Go"),
    way("clang-format", &["--assume-filename=FILE"], &["c", "h", "cc", "cpp", "cxx", "hh", "hpp", "hxx", "ino", "m", "mm", "proto", "cs", "java"], "It comes with LLVM"),
    way("zig", &["fmt", "--stdin"], &["zig"], "It comes with Zig"),
    way("taplo", &["format", "-"], &["toml"], "cargo install taplo-cli"),
    way("shfmt", &["-filename", "FILE"], &["sh", "bash", "zsh"], "https://github.com/mvdan/sh"),
    way("stylua", &["--stdin-filepath", "FILE", "-"], &["lua"], "cargo install stylua"),
    way("swift-format", &["format"], &["swift"], "It comes with Swift"),
    way("ktfmt", &["-"], &["kt", "kts"], "https://github.com/facebook/ktfmt"),
    way("dart", &["format", "--output=show", "--show=none", "--summary=none"], &["dart"], "It comes with Dart"),
    way("terraform", &["fmt", "-"], &["tf", "tfvars"], "It comes with Terraform"),
    way("nixfmt", &[], &["nix"], "https://github.com/NixOS/nixfmt"),
    way("ormolu", &["--stdin-input-file", "FILE"], &["hs"], "https://github.com/tweag/ormolu"),
    way("ocamlformat", &["--name", "FILE", "-"], &["ml", "mli"], "opam install ocamlformat"),
    way("mix", &["format", "-"], &["ex", "exs"], "It comes with Elixir"),
    way("verible-verilog-format", &["-"], &["v", "sv", "svh", "vh"], "https://github.com/chipsalliance/verible"),
    way("cmake-format", &["-"], &["cmake"], "uv tool install cmakelang"),
];

/// The file in Kernel's settings folder that lists the projects which format a file when it is saved.
pub const SAVE_FILE: &str = "format-on-save.json";

fn save_list(settings: &Path) -> Vec<String> {
    std::fs::read_to_string(settings.join(SAVE_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Whether this project formats a file when it is saved. Off for every project until the person turns it on for that one.
/// A project is known by its real folder, as a trust is. This only says what the person chose: the formatter is a program,
/// and it runs only in a folder that is trusted (`format` asks).
pub fn on_save(settings: &Path, project: &Path) -> bool {
    crate::trust::key(project).is_some_and(|k| save_list(settings).contains(&k))
}

/// Turns format on save on or off for one project, and keeps the choice for the next start.
pub fn set_on_save(settings: &Path, project: &Path, on: bool) -> Result<(), String> {
    let key = crate::trust::key(project).ok_or("This folder is not there any more.")?;
    let mut all = save_list(settings);
    all.retain(|k| *k != key);
    if on {
        all.push(key);
    }
    std::fs::create_dir_all(settings).map_err(|e| e.to_string())?;
    let half = settings.join(format!("{SAVE_FILE}.{}.tmp", std::process::id()));
    std::fs::write(&half, serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::rename(&half, settings.join(SAVE_FILE)).map_err(|e| e.to_string())
}

/// Why a file was not formatted.
#[derive(Debug, Clone, PartialEq)]
pub enum No {
    /// Nobody formats this kind of file.
    Unknown,
    /// The program, and how to get it.
    Missing(&'static str, &'static str),
    /// What the program said, mostly a mistake in the code.
    Failed(String),
}

fn ending(path: &Path) -> Option<String> {
    Some(path.extension()?.to_str()?.to_lowercase())
}

/// Programs that a project brings along, such as prettier in node_modules, come before those of the computer: the
/// project may need that very version. Only the file's own project is looked in, up to the folder that holds its `.git`:
/// a folder above it, such as Downloads with a node_modules of its own, is somebody else's and starts nothing. A file in
/// no repository gets the computer's programs only.
fn near(program: &str, path: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { format!("{program}.cmd") } else { program.into() };
    let exe = if cfg!(windows) { format!("{program}.exe") } else { program.into() };
    let folders: Vec<&Path> = path.ancestors().skip(1).collect();
    let top = folders.iter().position(|d| d.join(".git").exists())?;
    folders[..=top].iter().flat_map(|d| [d.join("node_modules").join(".bin").join(&name), d.join(".venv").join(if cfg!(windows) { "Scripts" } else { "bin" }).join(&exe)]).find(|p| p.is_file())
}

/// The program that formats this file, when one is here.
pub fn program(path: &Path) -> Result<String, No> {
    find(path).map(|(w, _)| w.program.to_string())
}

fn find(path: &Path) -> Result<(&'static Way, PathBuf), No> {
    let end = ending(path).ok_or(No::Unknown)?;
    let mut first = None;
    for w in WAYS.iter().filter(|w| w.ends.contains(&end.as_str())) {
        if let Some(p) = near(w.program, path).or_else(|| which(w.program)) {
            return Ok((w, p));
        }
        first.get_or_insert(w);
    }
    Err(first.map_or(No::Unknown, |w| No::Missing(w.program, w.get)))
}

/// The text as the program of its language writes it.
pub fn format(text: &str, path: &Path) -> Result<String, No> {
    // A formatter and its settings may come with the project (A34): none runs before the folder is trusted.
    crate::trust::check(path.parent().unwrap_or(path)).map_err(No::Failed)?;
    let (w, program) = find(path)?;
    let mut args: Vec<String> = w.args.iter().map(|a| a.replace("FILE", &path.to_string_lossy())).collect();
    if w.program == "rustfmt" {
        // It does not look for the edition by itself when the text comes over its input.
        args.extend(["--edition".into(), edition(path)]);
    }
    let dir = path.parent().filter(|d| d.is_dir()).unwrap_or(Path::new("."));
    let new = run(&program, &args, dir, text, Duration::from_secs(15)).map_err(No::Failed)?;
    // An empty answer to a full file can only be a fault, and saving it would lose the work.
    if new.trim().is_empty() && !text.trim().is_empty() {
        return Err(No::Failed(format!("{} gave back nothing, so the file stays as it is", w.program)));
    }
    Ok(new)
}

/// The edition in the nearest Cargo.toml that says one.
fn edition(path: &Path) -> String {
    path.ancestors().skip(1).filter_map(|d| std::fs::read_to_string(d.join("Cargo.toml")).ok()).find_map(|t| {
        t.lines().filter_map(|l| l.trim().strip_prefix("edition")).filter_map(|l| l.trim_start().strip_prefix('=')).map(|l| l.trim().trim_matches('"').to_string()).find(|e| e.len() == 4 && e.bytes().all(|b| b.is_ascii_digit()))
    }).unwrap_or_else(|| "2021".into())
}

fn run(program: &Path, args: &[String], dir: &Path, text: &str, limit: Duration) -> Result<String, String> {
    let name = program.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let mut c = Command::new(program);
    c.args(args).current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    let mut child = c.spawn().map_err(|e| format!("{name} did not start: {e}"))?;
    // Writing and reading at once: a program may answer before it has read everything.
    let mut input = child.stdin.take().ok_or("no input")?;
    let bytes = text.as_bytes().to_vec();
    let write = std::thread::spawn(move || { let _ = input.write_all(&bytes); });
    let read = |mut p: Box<dyn Read + Send>| std::thread::spawn(move || { let mut v = vec![]; let _ = p.read_to_end(&mut v); v });
    let out = read(Box::new(child.stdout.take().ok_or("no output")?));
    let err = read(Box::new(child.stderr.take().ok_or("no output")?));
    let began = Instant::now();
    let ok = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s.success(),
            None if began.elapsed() > limit => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} took longer than {} s", limit.as_secs()));
            }
            None => std::thread::sleep(Duration::from_millis(3)),
        }
    };
    let _ = write.join();
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if !ok {
        let said = String::from_utf8_lossy(&err);
        let line = said.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it said nothing");
        return Err(format!("{name}: {line}"));
    }
    String::from_utf8(out).map_err(|_| format!("{name} gave back something that is no text"))
}

/// The lines that are not as they were, as one piece each: so the cursor and everything around stays where it is.
/// From, to (in lines of the old text, the end not counted), and what comes there.
pub fn pieces(old: &str, new: &str) -> Vec<(usize, usize, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.split_inclusive('\n').collect(), new.split_inclusive('\n').collect());
    let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    if a.is_empty() && b.is_empty() {
        return vec![];
    }
    // The longest way of lines that stay. Very large changes are one piece: nobody wants to wait for a nicer one.
    if a.len() * b.len() > 4_000_000 {
        return vec![(head, head + a.len(), b.concat())];
    }
    let w = b.len() + 1;
    let mut best = vec![0u32; (a.len() + 1) * w];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            best[i * w + j] = if a[i] == b[j] { best[(i + 1) * w + j + 1] + 1 } else { best[(i + 1) * w + j].max(best[i * w + j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, vec![]);
    while i < a.len() || j < b.len() {
        let (from, at) = (i, j);
        while i < a.len() && j < b.len() && a[i] != b[j] || (i < a.len()) != (j < b.len()) {
            if j >= b.len() || (i < a.len() && best[(i + 1) * w + j] >= best[i * w + j + 1]) { i += 1 } else { j += 1 }
        }
        if i > from || j > at {
            out.push((head + from, head + i, b[at..j].concat()));
        }
        while i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
        }
    }
    out
}

#[cfg(test)]
mod tests {

    /// A34: a prettier in a folder above the project, such as Downloads, is not started for a file of the project.
    #[test]
    fn only_the_files_own_project_brings_a_program() {
        let d = std::env::temp_dir().join(format!("kernel-format-near-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let name = if cfg!(windows) { "prettier.cmd" } else { "prettier" };
        for f in [format!("node_modules/.bin/{name}"), "proj/src/a.js".into(), "loose/b.js".into()] {
            std::fs::create_dir_all(d.join(&f).parent().unwrap()).unwrap();
            std::fs::write(d.join(&f), "x").unwrap();
        }
        std::fs::create_dir_all(d.join("proj/.git")).unwrap();
        assert_eq!(super::near("prettier", &d.join("proj/src/a.js")), None, "the prettier above the project was taken");
        assert_eq!(super::near("prettier", &d.join("loose/b.js")), None, "a file in no repository took a program from a folder above");
        std::fs::create_dir_all(d.join("proj/node_modules/.bin")).unwrap();
        std::fs::write(d.join(format!("proj/node_modules/.bin/{name}")), "x").unwrap();
        assert_eq!(super::near("prettier", &d.join("proj/src/a.js")), Some(d.join(format!("proj/node_modules/.bin/{name}"))));
        std::fs::remove_dir_all(d).unwrap();
    }
    use super::*;

    fn put(old: &str, p: &[(usize, usize, String)]) -> String {
        let l: Vec<&str> = old.split_inclusive('\n').collect();
        let (mut o, mut at) = (String::new(), 0);
        for (a, b, t) in p {
            o += &l[at..*a].concat();
            o += t;
            at = *b;
        }
        o + &l[at..].concat()
    }

    #[test]
    fn only_the_lines_that_change_are_touched() {
        assert!(pieces("a\nb\n", "a\nb\n").is_empty());
        assert_eq!(pieces("a\nb\nc\nd\ne\n", "a\nB\nc\nd\nE\n"), [(1, 2, "B\n".to_string()), (4, 5, "E\n".into())]);
        assert_eq!(pieces("a\nb", "a\nb\n"), [(1, 2, "b\n".to_string())]);
        let mut s = 7u64;
        let mut dice = |n: u64| { s ^= s << 13; s ^= s >> 7; s ^= s << 17; s % n };
        for _ in 0..3000 {
            let mut make = || { let n = dice(9); let mut t: String = (0..n).map(|_| ["a\n", "b\n", "\n", "cc\n"][dice(4) as usize]).collect(); if dice(3) == 0 { t.push('x'); } t };
            let (a, b) = (make(), make());
            assert_eq!(put(&a, &pieces(&a, &b)), b, "{a:?} {b:?}");
        }
    }

    #[test]
    fn a_kind_of_file_nobody_formats_is_said() {
        let d = crate::trust::room();
        assert_eq!(format("x", &d.join("notes.txt")), Err(No::Unknown));
        assert_eq!(format("x", &d.join("Makefile")), Err(No::Unknown));
    }

    #[test]
    fn rust_is_formatted_by_the_rules_of_its_project() {
        // rustup puts a `rustfmt` on the path also where the formatter itself was not installed: that one cannot start.
        let starts = || std::process::Command::new("rustfmt").arg("--version").output().is_ok_and(|o| o.status.success());
        if which("rustfmt").is_none() || (cfg!(windows) && !starts()) {
            use std::io::Write;
            let _ = writeln!(std::io::stdout().lock(), "\nSKIPPED: no rustfmt on this computer, so formatting Rust is NOT proven here");
            return;
        }
        let d = crate::trust::room().join("format");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\nedition = \"2024\"\n").unwrap();
        std::fs::write(d.join("rustfmt.toml"), "tab_spaces = 2\n").unwrap();
        let f = d.join("src/main.rs");
        assert_eq!(edition(&f), "2024");
        assert_eq!(format("fn main( ) {\nlet x=1 ;\n}\n", &f).unwrap(), "fn main() {\n  let x = 1;\n}\n");
        assert!(matches!(format("fn main( {", &f), Err(No::Failed(e)) if e.contains("rustfmt")));
        std::fs::remove_dir_all(d).unwrap();
    }
}

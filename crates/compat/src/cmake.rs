//! `CMakeLists.txt`: configure and build, test, and run the programs it names.

use std::io::Read;
use std::path::Path;

use crate::presets::{self, Preset};
use crate::shell::quote;
use crate::task::{Task, TaskGroup, TaskSource};
use crate::{Os, io};

/// One `name(arg arg)` call.
#[derive(Debug, PartialEq)]
struct Call {
    name: String,
    args: Vec<String>,
}

pub fn tasks(root: &Path, text: &str, os: Os, notes: &mut Vec<String>) -> Vec<Task> {
    let calls = calls(text);
    // The Pico task that loads the board builds in `build`, so the plain tasks stay the ones that go with it.
    if !text.contains("pico_sdk_init") {
        match presets::read(root) {
            Ok(p) if p.any => {
                notes.extend(p.left.iter().map(|l| format!("CMake presets: {l}.")));
                return of_presets(root, &calls, &p.list, os, notes);
            }
            Ok(_) => {}
            Err(e) => {
                notes.push(format!("CMake presets: {e}. No CMake task is offered."));
                return Vec::new();
            }
        }
    }
    let task = |name: &str, command: String, group| Task::new(TaskSource::CMake, name, command, root, group);
    let build = "cmake -S . -B build && cmake --build build";
    let mut out = vec![task("cmake: build", build.into(), TaskGroup::Build)];
    if has_tests(&calls) {
        // A Visual Studio build holds several configurations and must be told one.
        let config = if os == Os::Windows { " -C Debug" } else { "" };
        out.push(task(
            "cmake: test",
            format!("{build} && ctest --test-dir build --output-on-failure{config}"),
            TaskGroup::Test,
        ));
    }
    for exe in executables(&calls) {
        out.push(task(
            &format!("cmake: run {exe}"),
            format!("{build} --target {} && {}", quote(os, &exe), run(os, "build", &exe)),
            TaskGroup::Run,
        ));
    }
    out
}

fn has_tests(calls: &[Call]) -> bool {
    let has = |n: &str| calls.iter().any(|c| c.name == n);
    has("enable_testing")
        || has("add_test")
        || calls.iter().any(|c| c.name == "include" && c.args.first().is_some_and(|a| a == "CTest"))
}

/// One Build task for each preset. Tests and programs are offered only where they can run on this computer: no toolchain file
/// is set, by the preset or by the project, and no program that is there already is for a different machine.
fn of_presets(root: &Path, calls: &[Call], list: &[Preset], os: Os, notes: &mut Vec<String>) -> Vec<Task> {
    let task = |name: String, command: String, group| Task::new(TaskSource::CMake, name, command, root, group);
    let programs = executables(calls);
    let here = !targets_a_chip(calls);
    let tested = has_tests(calls);
    let (mut out, mut more) = (Vec::new(), Vec::new());
    for p in list {
        let Some(build) = p.line(os, &[]) else {
            notes.push(if p.looks_like_an_option() {
                format!("CMake presets: the preset {:?} has no task: a tool would read a name that starts with a dash as an option.", p.name)
            } else {
                format!("CMake presets: the preset {:?} has no task: it has no build preset and no build folder.", p.name)
            });
            continue;
        };
        out.push(task(p.build_task(), build.clone(), TaskGroup::Build));
        let Some(folder) = p.folder.as_deref().filter(|_| here && !p.cross && !programs.iter().any(|exe| for_a_chip(root, p, exe, os))) else { continue };
        if tested {
            let config = if os == Os::Windows { " -C Debug" } else { "" };
            more.push(task(format!("cmake: test {}", p.name), format!("{build} && ctest --test-dir {} --output-on-failure{config}", quote(os, folder)), TaskGroup::Test));
        }
        for exe in &programs {
            if let (Some(build), Some(start)) = (p.line(os, &["--target", exe.as_str()]), start(os, folder, exe)) {
                more.push(task(format!("cmake: run {exe} ({})", p.name), format!("{build} && {start}"), TaskGroup::Run));
            }
        }
    }
    out.extend(more);
    out
}

/// Whether the project itself sets a toolchain or a target system, as one without a toolchain file in its presets does.
fn targets_a_chip(calls: &[Call]) -> bool {
    calls.iter().any(|c| match c.name.as_str() {
        "set" => c.args.first().is_some_and(|a| a == "CMAKE_TOOLCHAIN_FILE" || a == "CMAKE_SYSTEM_NAME"),
        "include" => c.args.first().is_some_and(|a| ["arm-none-eabi", "riscv", "toolchain"].iter().any(|w| a.to_lowercase().contains(w))),
        _ => false,
    })
}

/// Whether a program of this name was built there for a different machine. Only a folder inside the project is looked into.
fn for_a_chip(root: &Path, p: &Preset, exe: &str, os: Os) -> bool {
    let Some(dir) = p.path(root).filter(|d| d.starts_with(root)) else { return false };
    [exe.to_string(), format!("{exe}.elf")].iter().map(|n| io::join(&dir, n)).filter(|f| f.starts_with(root) && f.is_file()).any(|f| {
        let mut head = [0u8; 20];
        std::fs::File::open(f).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head.starts_with(b"\x7fELF") && !runs_here(&head, os)
    })
}

/// Whether this computer can start an ELF with these first 20 bytes.
fn runs_here(head: &[u8; 20], os: Os) -> bool {
    let machine = [head[18], head[19]];
    let machine = if head[5] == 2 { u16::from_be_bytes(machine) } else { u16::from_le_bytes(machine) };
    let own: &[u16] = match std::env::consts::ARCH {
        "x86_64" => &[62, 3],
        "x86" => &[3],
        "aarch64" => &[183],
        "riscv64" => &[243],
        _ => &[],
    };
    os == Os::Linux && own.contains(&machine)
}

/// The line that starts a program of a preset. None when the folder has a sign that this line cannot hold on Windows.
fn start(os: Os, folder: &str, exe: &str) -> Option<String> {
    if os == Os::Windows {
        let dir = folder.strip_prefix("./").unwrap_or(folder).replace('/', "\\");
        return (!dir.contains(['"', '%', '^', '&', '|', '<', '>']) && !exe.contains(['"', '%', '^', '&', '|', '<', '>'])).then(|| run(os, &dir, exe));
    }
    let from = if folder.starts_with(['/', '.']) { "" } else { "./" };
    Some(quote(os, &format!("{from}{folder}/{exe}")))
}

/// Programs whose name is written out. One made from a variable is not known
/// without running CMake.
pub fn programs(text: &str) -> Vec<String> {
    executables(&calls(text))
}

fn executables(calls: &[Call]) -> Vec<String> {
    let project = calls.iter().find(|c| c.name == "project").and_then(|c| c.args.first());
    let mut out: Vec<String> = Vec::new();
    for c in calls.iter().filter(|c| c.name == "add_executable") {
        if c.args.iter().skip(1).take(2).any(|a| a == "IMPORTED" || a == "ALIAS") {
            continue;
        }
        let Some(name) = c.args.first() else { continue };
        let name = match project {
            Some(p) => name.replace("${PROJECT_NAME}", p).replace("${CMAKE_PROJECT_NAME}", p),
            None => name.clone(),
        };
        if !name.contains('$') && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The line that starts a built program. Visual Studio puts it one folder deeper.
pub fn run(os: Os, dir: &str, exe: &str) -> String {
    if os == Os::Windows {
        let (deep, flat) = (format!("\"{dir}\\Debug\\{exe}.exe\""), format!("\"{dir}\\{exe}.exe\""));
        return format!("(if exist {deep} ({deep}) else ({flat}))");
    }
    quote(os, &format!("./{dir}/{exe}"))
}

fn calls(text: &str) -> Vec<Call> {
    let mut out: Vec<Call> = Vec::new();
    let mut word = String::new();
    let mut depth = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '#' => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                end_word(&mut word, depth, &mut out);
            }
            '"' if depth > 0 => {
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        c => word.push(c),
                    }
                }
            }
            '(' => {
                if depth == 0 {
                    out.push(Call { name: std::mem::take(&mut word).to_lowercase(), args: Vec::new() });
                } else {
                    end_word(&mut word, depth, &mut out);
                }
                depth += 1;
            }
            ')' => {
                end_word(&mut word, depth, &mut out);
                depth = depth.saturating_sub(1);
            }
            // `name (` is a call too, so a space outside brackets drops nothing.
            c if c.is_whitespace() => {
                if depth > 0 || c == '\n' {
                    end_word(&mut word, depth, &mut out);
                }
            }
            c => word.push(c),
        }
    }
    out
}

fn end_word(word: &mut String, depth: usize, out: &mut [Call]) {
    let w = std::mem::take(word);
    if depth > 0
        && !w.is_empty()
        && let Some(call) = out.last_mut()
    {
        call.args.push(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_programs() {
        let t = "# add_executable(no a.c)\nproject(Amp C)\nADD_EXECUTABLE (${PROJECT_NAME} main.c\n  b.c) # x\nadd_executable(\"two words\" x.c)\nadd_executable(ext IMPORTED)\nadd_executable(${X}_t t.c)\nif((A) AND (B))\nadd_executable(deep d.c)\nendif()\nadd_executable(open";
        assert_eq!(programs(t), ["Amp", "two words", "deep"]);
        assert!(programs(")))((").is_empty());
    }

    #[test]
    fn a_program_of_a_preset_is_started_from_its_folder() {
        assert_eq!(start(Os::Linux, "./build/Debug", "amp").unwrap(), "./build/Debug/amp");
        assert_eq!(start(Os::Linux, "out", "a b").unwrap(), "'./out/a b'");
        assert_eq!(start(Os::Linux, "/w/out", "amp").unwrap(), "/w/out/amp");
        assert_eq!(start(Os::Windows, "./build/Debug", "amp").unwrap(), r#"(if exist "build\Debug\Debug\amp.exe" ("build\Debug\Debug\amp.exe") else ("build\Debug\amp.exe"))"#);
        assert_eq!(start(Os::Windows, "./%X%", "amp"), None);
    }

    #[test]
    fn an_elf_says_which_machine_it_is_for() {
        let mut head = [0u8; 20];
        head[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
        head[18] = 40;
        assert!(!runs_here(&head, Os::Linux), "an ARM program of 32 bits");
        (head[4], head[18]) = (2, 62);
        assert_eq!(runs_here(&head, Os::Linux), cfg!(target_arch = "x86_64"));
        assert!(!runs_here(&head, Os::Mac) && !runs_here(&head, Os::Windows), "no ELF starts there");
    }

    #[test]
    fn run_lines() {
        assert_eq!(run(Os::Linux, "build", "a b"), "'./build/a b'");
        assert_eq!(
            run(Os::Windows, "build", "amp"),
            r#"(if exist "build\Debug\amp.exe" ("build\Debug\amp.exe") else ("build\amp.exe"))"#
        );
    }
}

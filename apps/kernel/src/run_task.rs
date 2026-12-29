//! Run the project's own tasks, and build twice to see whether the same source gives the same binary.
//!
//! `kernel-cli run [NAME] [--repo FOLDER]`: with no name, lists the tasks Kernel found in the project's files. With a name,
//! runs it, after the tasks it depends on, and ends with the task's own exit code.
//!
//! `kernel-cli build-twice --build COMMAND --artifact FILE [--compiler PROGRAM] [--record FILE] [--repo FOLDER]`: copies the
//! project into two new folders, builds each, compares the artifacts as `same-build` does, and writes down the command, the
//! SHA-256 and what each `--compiler --version` prints.
//!
//! Both run what the project brings, so both ask the same trust as the window: a folder that was not trusted there is refused.

use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::field;
use quarter_compat::{ProjectSetup, Task};

pub const RUN_USAGE: &str = "kernel-cli run [NAME] [--repo FOLDER]\n\nExit: the task's own code; 2 refused or not found.";
pub const TWICE_USAGE: &str = "kernel-cli build-twice --build COMMAND --artifact FILE [--compiler NAMES] [--record FILE] [--repo FOLDER] [--json]\n\n  --artifact  the built file, from the project's top folder\n\nExit 0 same bytes, 1 they differ, 3 the compilers differ, 5 same but no compiler record, 2 bad input or a build failed.";

/// The settings folder of the Kernel window, where its trusted folders stand.
pub(crate) fn window_settings() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")?
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support")
    } else {
        var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))?
    };
    Some(base.join("Quarter/Kernel"))
}

/// Trust is read from where the window keeps it. `kernel-cli` calls this before anything else, so that no command asks
/// without it. Without a settings folder nothing is trusted.
pub fn use_window_settings() {
    if let Some(dir) = window_settings() {
        crate::trust::set_settings(&dir);
    }
}

/// How to go on, behind the words of a refusal on the command line.
pub(crate) const HOW: &str = "Open the folder in the Kernel window and trust it.";

pub(crate) fn trusted(root: &Path) -> Result<(), String> {
    window_settings().ok_or("Kernel's settings folder cannot be found, so no trust can be read")?;
    use_window_settings();
    crate::trust::check(root).map_err(|e| format!("{e} {HOW}"))
}

fn shell(command: &str, cwd: &Path, env: &[(String, String)]) -> Command {
    let mut c = Command::new(if cfg!(windows) { "cmd" } else { "sh" });
    #[cfg(windows)]
    {
        // cmd does not know the \" that is written for a quote in an argument. So the command goes to it as it stands, in the
        // two quotes that /S takes off.
        use std::os::windows::process::CommandExt;
        c.raw_arg(format!("/S /C \"{command}\""));
    }
    #[cfg(not(windows))]
    c.arg("-c").arg(command);
    c.current_dir(cwd).envs(env.iter().cloned());
    c
}

/// Why this task must not be run: a variable in it has no value, and the shell would read it as empty.
pub fn unfilled(t: &quarter_compat::Task) -> Option<String> {
    let text = [t.command.clone(), t.cwd.to_string_lossy().into_owned()].into_iter().chain(t.env.iter().map(|(_, v)| v.clone())).collect::<Vec<_>>().join(" ");
    let missing = t.missing();
    let unset = t.warning.as_ref().is_some_and(|w| ["is not set", "has no value", "no folder named", "does not exist"].iter().any(|x| w.contains(x)));
    if let Some(m) = matches!(t.source, quarter_compat::TaskSource::JetBrains).then(|| macro_left(&text)).flatten() {
        return Some(format!("{m} is a JetBrains macro that Kernel does not fill in"));
    }
    if missing.is_empty() && !text.contains("${") && !unset {
        return None;
    }
    Some(t.warning.clone().unwrap_or_else(|| if missing.is_empty() { "a ${...} in it was not filled in".into() } else { format!("no value for {}", missing.join(", ")) }))
}

/// What has to run for this task, in order: first the tasks that it waits for, each once, then its own command. It is made
/// from the task itself and not from its name, as two tasks can have one name. An error says why none of it may run.
pub fn steps(setup: &ProjectSetup, task: &Task) -> Result<Vec<Task>, String> {
    if let Some(why) = unfilled(task) {
        return Err(why);
    }
    let mut all: Vec<Task> = vec![];
    for name in &task.depends_on {
        for t in setup.plan(name)? {
            if t != task && !all.contains(t) {
                all.push(t.clone());
            }
        }
    }
    if let Some((t, why)) = all.iter().find_map(|t| Some((t, unfilled(t)?))) {
        return Err(format!("it needs {}, and {why}", t.name));
    }
    all.push(task.clone());
    all.retain(|t| !t.command.trim().is_empty());
    if all.is_empty() {
        return Err("neither it nor what it depends on has a command".into());
    }
    Ok(all)
}

/// The steps as one line for a shell, which stops at the first that fails: each in its own folder and with its own
/// variables. Nothing where cmd.exe cannot do that in one line, as with steps in two folders.
pub fn one_line(steps: &[Task], windows: bool) -> Option<String> {
    use quarter_cdev::wsl::quote;
    let first = steps.first()?;
    if windows {
        let same = steps.iter().all(|t| t.cwd == first.cwd && t.env == first.env);
        return same.then(|| steps.iter().map(|t| format!("({})", t.command)).collect::<Vec<_>>().join(" && "));
    }
    let step = |t: &Task| {
        let env: String = t.env.iter().map(|(k, v)| format!("{} ", quote(&format!("{k}={v}")))).collect();
        format!("cd {} && env {env}sh -c {}", quote(&t.cwd.to_string_lossy()), quote(&t.command))
    };
    Some(steps.iter().map(step).collect::<Vec<_>>().join(" && "))
}

/// The first `$Name$` or `$Name:argument$` in a JetBrains task. Two variables of the script's own that stand together
/// (`$dir$file`, `$HOME:$PATH`) are not one: the second `$` starts a name, and the first is set here or in the script.
fn macro_left(text: &str) -> Option<&str> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    for (i, _) in text.match_indices('$') {
        let rest = &text[i + 1..];
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let n = rest.find(|c| !word(c)).unwrap_or(rest.len());
        let name = &rest[..n];
        let close = match rest[n..].chars().next() {
            Some('$') => n,
            Some(':') => match rest[n..].find('$') {
                Some(k) => n + k,
                None => continue,
            },
            _ => continue,
        };
        let another = rest[close + 1..].starts_with(|c: char| word(c) || c == '{');
        let own = std::env::var_os(name).is_some() || text.contains(&format!("{name}=")) || text.contains(&format!("for {name} in")) || text.contains(&format!("read {name}"));
        if !(another && own) {
            return Some(&text[i..i + close + 2]);
        }
    }
    None
}

pub fn run_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo"], &[], RUN_USAGE)?;
    let root = std::path::absolute(o.one("repo")?.unwrap_or(".")).map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let setup = ProjectSetup::load(&root);
    let name = match o.pos.as_slice() {
        [] => {
            let mut t = String::new();
            for x in &setup.tasks {
                t += &format!("{}\t{}\n", x.name, x.command);
            }
            if t.is_empty() {
                t = "No task was found in this project's files.\n".into();
            }
            return Ok((t, 0));
        }
        [n] => n,
        _ => return Err(format!("one task name is needed\n\n{RUN_USAGE}")),
    };
    let plan = setup.plan(name)?;
    // A variable that was not filled in would be empty to the shell: `"${fileDirname}/build"` would be `/build`.
    for t in &plan {
        if let Some(why) = unfilled(t) {
            return Err(format!("the task {} is not run: {why}", t.name));
        }
    }
    trusted(&root)?;
    for t in plan {
        if t.command.is_empty() {
            continue;
        }
        // The output goes straight to the person as it comes.
        let status = shell(&t.command, &t.cwd, &t.env).status().map_err(|e| format!("{} could not start: {e}", t.name))?;
        if !status.success() {
            let code = status.code().unwrap_or(1);
            return Ok((format!("Task {} failed with exit {code}.\n", t.name), code));
        }
    }
    Ok((format!("Task {name} finished.\n"), 0))
}

pub fn twice_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(twice(args))
}

/// Copies the files of a tree. Links are copied as what they point at only when they stay inside the tree.
fn copy(from: &Path, to: &Path, top: &Path, depth: u8) -> Result<(), String> {
    if depth > 32 {
        return Err(format!("{}: folders nested too deep", from.display()));
    }
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for e in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let e = e.map_err(|e| e.to_string())?;
        let (a, b) = (e.path(), to.join(e.file_name()));
        let kind = e.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            copy(&a, &b, top, depth + 1)?;
        } else if kind.is_file() {
            std::fs::copy(&a, &b).map_err(|e| format!("{}: {e}", a.display()))?;
        } else if let Ok(real) = crate::place::real(&a) {
            if !real.starts_with(top) || !real.is_file() {
                return Err(format!("{} is a link that leads out of the project: it is not copied", a.display()));
            }
            std::fs::copy(&real, &b).map_err(|e| format!("{}: {e}", a.display()))?;
        }
    }
    Ok(())
}

fn version(program: &str) -> Option<String> {
    let o = Command::new(program).arg("--version").output().ok().filter(|o| o.status.success())?;
    String::from_utf8_lossy(&o.stdout).lines().next().map(str::to_string).filter(|l| !l.is_empty())
}

/// The files Git tracks under the folder, so that nothing an earlier build left behind is copied. An error says why that
/// cannot be known.
fn tracked(root: &Path) -> Result<Vec<PathBuf>, String> {
    let list = quarter_engine::git::reads(root).text(&["ls-files", "-z"]).map_err(|e| format!("Git does not list its files ({e})"))?;
    let all: Vec<PathBuf> = list.split('\0').map(str::trim).filter(|s| !s.is_empty()).map(PathBuf::from).collect();
    if all.is_empty() {
        return Err("Git tracks no file here".into());
    }
    Ok(all)
}

fn copy_tracked(root: &Path, to: &Path, files: &[PathBuf]) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for f in files {
        let (a, b) = (root.join(f), to.join(f));
        // A file that was deleted and not yet staged is left out, as it is in the folder.
        let Ok(real) = crate::place::real(&a) else { continue };
        if !real.starts_with(root) {
            return Err(format!("{} is a link that leads out of the project: it is not copied", a.display()));
        }
        if real.is_file() {
            std::fs::create_dir_all(b.parent().unwrap_or(to)).map_err(|e| format!("{}: {e}", b.display()))?;
            std::fs::copy(&real, &b).map_err(|e| format!("{}: {e}", a.display()))?;
        }
    }
    Ok(())
}

fn twice(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["build", "artifact", "compiler", "record", "repo"], &["json"], TWICE_USAGE)?;
    let build = o.need("build", TWICE_USAGE)?;
    let artifact = o.need("artifact", TWICE_USAGE)?;
    if Path::new(artifact).is_absolute() || artifact.split(['/', '\\']).any(|p| p == "..") {
        return Err("--artifact must be a path inside the project".into());
    }
    let root = std::path::absolute(o.one("repo")?.unwrap_or(".")).and_then(crate::place::real).map_err(|e| e.to_string())?;
    trusted(&root)?;
    let base = std::env::temp_dir().join(format!("kernel-twice-{}", std::process::id()));
    // Folders of different names and lengths, so a path written into the binary shows.
    let folders = [base.join("first"), base.join("second-build")];
    // What keeps a "same bytes" from being a pass.
    let mut open: Vec<String> = vec![];
    let files = match tracked(&root) {
        Ok(f) => {
            if let Some(x) = f.iter().find(|f| f.extension().and_then(|e| e.to_str()).is_some_and(|e| ["o", "obj", "a", "lib", "gch", "pch", "elf", "so"].contains(&e))) {
                open.push(format!("{} is tracked by Git and looks like a built file: a build may only have reused it", x.display()));
            }
            if f.iter().any(|f| root.join(f).is_dir()) {
                open.push("there is a submodule, whose files are not copied".into());
            }
            Some(f)
        }
        Err(e) => {
            open.push(format!("{e}: files left by an earlier build cannot be told from sources, and a build may only have reused them"));
            None
        }
    };
    // Only tracked files are copied, so a source not yet added is missing from both builds, which then agree.
    if files.is_some() {
        let record = o.one("record")?.and_then(|r| std::path::absolute(r).ok());
        match quarter_engine::git::reads(&root).text(&["ls-files", "-z", "--others", "--exclude-standard"]) {
            Ok(list) => {
                let new: Vec<&str> = list.split('\0').filter(|p| !p.is_empty() && Path::new(p) != Path::new(artifact) && record.as_ref() != Some(&root.join(p))).collect();
                if !new.is_empty() {
                    let named = new.iter().take(10).copied().collect::<Vec<_>>().join(", ");
                    open.push(format!("{} file(s) not added to Git are not copied, so what was built may not be this folder's: {named}", new.len()));
                }
            }
            Err(e) => open.push(format!("Git does not list the files not yet added ({e})")),
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    // A folder that could not be taken away is somebody else's, who could change what is built in it.
    std::fs::create_dir(&base).map_err(|e| format!("{}: {e}", base.display()))?;
    let done = (|| -> Result<(String, i32), String> {
        let mut built = vec![];
        for (i, f) in folders.iter().enumerate() {
            match &files {
                Some(list) => copy_tracked(&root, f, list)?,
                None => copy(&root, f, &root, 0)?,
            }
            // A file that was built before would be compared with itself.
            let out = f.join(artifact);
            if out.exists() {
                std::fs::remove_file(&out).map_err(|e| format!("{}: {e}", out.display()))?;
            }
            if i == 1 {
                // So that a time written into the binary differs.
                std::thread::sleep(std::time::Duration::from_millis(1100));
            }
            let r = shell(build, f, &[]).output().map_err(|e| format!("the build could not start: {e}"))?;
            if !r.status.success() {
                return Err(format!("build {} failed: {}{}", i + 1, r.status, String::from_utf8_lossy(&r.stderr)));
            }
            if !out.is_file() {
                return Err(format!("build {} ran but made no {artifact} (a clean step may be needed in the command)", i + 1));
            }
            built.push(out);
        }
        let mut words: Vec<String> = built.iter().map(|p| p.display().to_string()).collect();
        if o.flag("json") {
            words.push("--json".into());
        }
        let (mut text, err, code) = crate::same_build::cli(&words);
        if code == 2 {
            return Err(err);
        }
        // The tools are always written down: those named, or else the usual C compiler of the computer (`cc`).
        let mut names: Vec<&str> = o.many("compiler").iter().flat_map(|l| l.split(',')).map(str::trim).filter(|c| !c.is_empty()).collect();
        if names.is_empty() {
            names.push(crate::unit_tests::usual_cc());
        }
        let mut tools = vec![];
        for c in names {
            match version(c) {
                Some(v) => tools.push(format!("{c}: {v}")),
                None => {
                    tools.push(format!("{c}: not known"));
                    open.push(format!("{c} was not found or gave no version"));
                }
            }
        }
        let held_back = code == 0 && !open.is_empty();
        let code = if held_back { 5 } else { code };
        if o.flag("json") {
            let mut v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            v["tools"] = serde_json::json!(tools);
            v["not_checked"] = serde_json::json!(open);
            v["exit"] = serde_json::json!(code);
            if held_back {
                v["result"] = serde_json::json!("Not checked: not a pass.");
            }
            text = format!("{v:#}\n");
        } else {
            if held_back {
                // The last line of the comparison is its result, which no longer holds.
                let body = text.trim_end().rsplit_once('\n').map_or("", |x| x.0);
                text = format!("{body}\nNot checked: not a pass.\n");
            }
            for t in &tools {
                text += &format!("Tool {t}\n");
            }
            for w in &open {
                text += &format!("Not checked {w}\n");
            }
        }
        if let Some(record) = o.one("record")? {
            let mut r = format!("build: {build}\nartifact: {artifact}\n");
            for (i, p) in built.iter().enumerate() {
                let bytes = std::fs::read(p).map_err(|e| e.to_string())?;
                let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
                r += &format!("sha256 of build {}: {sum}\n", i + 1);
            }
            r += &format!("same bytes: {}\n", if code == 0 || code == 5 { "yes" } else { "no" });
            for t in &tools {
                r += &format!("tool {t}\n");
            }
            std::fs::write(record, r).map_err(|e| format!("{record}: {e}"))?;
        }
        Ok((text, code))
    })();
    let _ = std::fs::remove_dir_all(&base);
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use quarter_compat::{LoadOptions, TaskGroup, TaskSource};

    fn task(name: &str, command: &str, after: &[&str]) -> Task {
        Task { name: name.into(), command: command.into(), cwd: "/p".into(), env: vec![], source: TaskSource::VsCode, group: TaskGroup::Build, depends_on: after.iter().map(|s| s.to_string()).collect(), warning: None }
    }

    /// A setup of these tasks and nothing from the disk.
    fn setup(tasks: Vec<Task>) -> ProjectSetup {
        let mut s = ProjectSetup::load_with(Path::new("/no/such/folder/of/kernel"), &LoadOptions::current());
        s.tasks = tasks;
        s
    }

    fn commands(s: &ProjectSetup, ix: usize) -> Result<Vec<String>, String> {
        Ok(steps(s, &s.tasks[ix])?.into_iter().map(|t| t.command).collect())
    }

    #[test]
    fn a_task_runs_after_what_it_depends_on() {
        let s = setup(vec![task("all", "make link", &["gen", "compile"]), task("gen", "make gen", &[]), task("compile", "make compile", &["gen"])]);
        assert_eq!(commands(&s, 0).unwrap(), ["make gen", "make compile", "make link"], "each runs once");
        assert_eq!(commands(&s, 1).unwrap(), ["make gen"]);
    }

    /// Before, the window gave the empty command to the shell, which ended with 0, and said "all is built".
    #[test]
    fn a_task_without_a_command_runs_what_it_depends_on_and_never_nothing() {
        let s = setup(vec![task("all", "", &["compile"]), task("compile", "make compile", &[]), task("empty", "", &["also empty"]), task("also empty", " ", &[])]);
        assert_eq!(commands(&s, 0).unwrap(), ["make compile"]);
        assert!(commands(&s, 2).unwrap_err().contains("has a command"));
    }

    #[test]
    fn what_cannot_be_run_is_named_and_nothing_runs() {
        let mut bad = task("gen", "gen ${input:port}", &[]);
        bad.warning = Some("port has no value".into());
        let s = setup(vec![task("all", "make", &["gen"]), bad, task("a", "x", &["b"]), task("b", "y", &["a"]), task("lost", "z", &["nobody"])]);
        let why = commands(&s, 0).unwrap_err();
        assert!(why.starts_with("it needs gen, and"), "{why}");
        assert!(commands(&s, 2).unwrap_err().contains("wait for each other"));
        assert!(commands(&s, 4).unwrap_err().contains("does not exist") || commands(&s, 4).unwrap_err().contains("no task named"));
    }

    /// `Makefile` and tasks.json can both have a task called build. The one that was pressed is the one that runs.
    #[test]
    fn of_two_tasks_with_one_name_the_pressed_one_runs() {
        let s = setup(vec![task("build", "npm run build", &[]), task("build", "make build", &[])]);
        assert_eq!(commands(&s, 1).unwrap(), ["make build"]);
    }

    #[test]
    fn steps_on_windows_are_one_line_only_in_one_folder() {
        let (a, mut b) = (task("a", "x || y", &[]), task("b", "z", &[]));
        assert_eq!(one_line(&[a.clone(), b.clone()], true).as_deref(), Some("(x || y) && (z)"));
        b.cwd = "/other".into();
        assert_eq!(one_line(&[a.clone(), b], true), None);
        let mut c = task("c", "z", &[]);
        c.env = vec![("K".into(), "v".into())];
        assert_eq!(one_line(&[a, c], true), None);
    }

    /// The line is given to a real shell: each step in its own folder and with its own variables, up to the first that fails.
    #[cfg(unix)]
    #[test]
    fn steps_are_one_line_for_a_shell() {
        let dir = std::env::temp_dir().join(format!("kernel-one-line-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("it's here")).unwrap();
        let (mut a, mut b, c) = (task("a", "echo \"$K\" > out.txt", &[]), task("b", "cat \"../it's here/out.txt\"; false || false", &[]), task("c", "echo never", &[]));
        (a.cwd, b.cwd) = (dir.join("it's here"), dir.join("it's here"));
        a.env = vec![("K".into(), "two words and a ' too".into())];
        let line = one_line(&[a, b, Task { cwd: dir.clone(), ..c }], false).unwrap();
        let out = Command::new("sh").arg("-c").arg(&line).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "two words and a ' too\n", "{line}");
        assert!(!out.status.success());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

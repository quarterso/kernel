//! Run configurations of the JetBrains IDEs: `.run/*.run.xml`,
//! `.idea/runConfigurations/*.xml` and the private ones in `workspace.xml`.

use std::path::{Path, PathBuf};

use roxmltree::{Document, Node};

use crate::launch::Launch;
use crate::shell::{line, quote, split_args};
use crate::task::{Task, TaskGroup, TaskSource, add_warning, guess, missing_text};
use crate::vars::Ctx;
use crate::{Os, cmake, io, manifests};

/// Parses XML from a JetBrains IDE. A DTD is refused, so no entity bombs.
pub fn parse(text: &str) -> Result<Document<'_>, String> {
    Document::parse(text.strip_prefix('\u{feff}').unwrap_or(text)).map_err(|e| e.to_string())
}

/// The child `<option name="X" ...>`.
pub fn option<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name("option") && c.attribute("name") == Some(name))
}

pub fn value<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    option(n, name)?.attribute("value")
}

pub fn read(ctx: &Ctx, notes: &mut Vec<String>) -> (Vec<Task>, Vec<Launch>) {
    let mut files: Vec<PathBuf> =
        io::list(&ctx.root.join(".run")).into_iter().filter(|p| io::file_name(p).ends_with(".run.xml")).collect();
    files.extend(io::list(&ctx.root.join(".idea/runConfigurations")).into_iter().filter(|p| io::has_ext(p, "xml")));
    files.push(ctx.root.join(".idea/workspace.xml"));
    let (mut tasks, mut launches): (Vec<Task>, Vec<Launch>) = (Vec::new(), Vec::new());
    let mut seen = std::collections::HashSet::new();
    for f in files {
        let from = f.strip_prefix(ctx.root).unwrap_or(&f).to_string_lossy().replace('\\', "/");
        let text = match io::read_text(&f) {
            Ok(Some(t)) => t,
            Ok(None) => continue,
            Err(e) => {
                notes.push(format!("Skipped {e}."));
                continue;
            }
        };
        let doc = match parse(&text) {
            Ok(d) => d,
            Err(e) => {
                notes.push(format!("Skipped {from}: {e}."));
                continue;
            }
        };
        for c in doc.descendants().filter(|n| n.has_tag_name("configuration") && n.attribute("default") != Some("true"))
        {
            let (Some(name), Some(kind)) = (c.attribute("name"), c.attribute("type")) else { continue };
            // A shared configuration stands before its private copy.
            if !seen.insert(name.to_string()) {
                continue;
            }
            let cfg = Config { c, ctx, name };
            match cfg.read(kind) {
                Ok((task, launch)) => {
                    tasks.extend(task.map(|t| cfg.finish(t)));
                    launches.extend(launch);
                }
                Err(why) => notes.push(format!("Skipped \"{name}\" in {from}: {why}.")),
            }
        }
    }
    (tasks, launches)
}

struct Config<'a, 'i, 'c> {
    c: Node<'a, 'i>,
    ctx: &'c Ctx<'c>,
    name: &'c str,
}

type Read = Result<(Option<Task>, Option<Launch>), String>;

impl Config<'_, '_, '_> {
    fn os(&self) -> Os {
        self.ctx.os
    }

    /// An option's value with the IDE's macros filled in. Empty counts as none.
    fn opt(&self, name: &str) -> Option<String> {
        value(self.c, name).filter(|v| !v.is_empty()).map(|v| self.text(v))
    }

    fn flag(&self, name: &str) -> bool {
        value(self.c, name) == Some("true")
    }

    fn attr(&self, name: &str) -> Option<String> {
        self.c.attribute(name).filter(|v| !v.is_empty()).map(|v| self.text(v))
    }

    /// The `value` of a child element that is not an `<option>`.
    fn child(&self, tag: &str) -> Option<String> {
        self.c
            .children()
            .find(|n| n.has_tag_name(tag))?
            .attribute("value")
            .filter(|v| !v.is_empty())
            .map(|v| self.text(v))
    }

    fn text(&self, v: &str) -> String {
        let root = self.ctx.root.to_string_lossy();
        let v = v.strip_prefix("file://").unwrap_or(v);
        let mut out = v.to_string();
        for m in ["$PROJECT_DIR$", "$ProjectFileDir$", "$MODULE_WORKING_DIR$", "$ContentRoot$"] {
            out = out.replace(m, &root);
        }
        if let Some(h) = self.ctx.home {
            out = out.replace("$USER_HOME$", &h.to_string_lossy());
        }
        for (m, v) in [
            ("$FilePath$", "${file}"),
            ("$FileDir$", "${fileDirname}"),
            ("$FileName$", "${fileBasename}"),
            ("$FileNameWithoutExtension$", "${fileBasenameNoExtension}"),
        ] {
            out = out.replace(m, v);
        }
        out
    }

    fn cwd(&self, set: Option<String>) -> PathBuf {
        set.map_or(self.ctx.root.to_path_buf(), |p| io::join(self.ctx.root, &p))
    }

    fn env(&self) -> Vec<(String, String)> {
        let envs = self.c.descendants().filter(|n| n.has_tag_name("env"));
        let mut out: Vec<(String, String)> =
            envs.filter_map(|e| Some((e.attribute("name")?.to_string(), self.text(e.attribute("value")?)))).collect();
        // Gradle and Maven settings write a map of entries.
        for e in self.c.descendants().filter(|n| n.has_tag_name("option") && n.attribute("name") == Some("env")) {
            let all = e.descendants().filter(|n| n.has_tag_name("entry"));
            out.extend(all.filter_map(|n| Some((n.attribute("key")?.to_string(), self.text(n.attribute("value")?)))));
        }
        out
    }

    fn task(&self, command: String, cwd: &Path, group: TaskGroup) -> Task {
        let mut t = Task::new(TaskSource::JetBrains, self.name, command, cwd, group);
        t.env = self.env();
        t
    }

    fn launch(&self, kind: &str, program: String, args: Vec<String>, cwd: &Path) -> Launch {
        let mut l = Launch::new(TaskSource::JetBrains, self.name, kind, program, args, cwd);
        l.env = self.env();
        l
    }

    /// A launch, and the task that does the same without a debugger.
    fn both(&self, mut l: Launch, group: TaskGroup) -> Read {
        for t in missing_text(&l.missing(), &[]) {
            add_warning(&mut l.warning, t);
        }
        // Quoting keeps `${file}` in one piece until the file is known.
        let words: Vec<&String> = l.runtime.iter().chain(&l.runtime_args).collect();
        let module: Vec<String> = l.module.iter().flat_map(|m| ["-m".to_string(), m.clone()]).collect();
        let program: Vec<&String> = Some(&l.program).filter(|p| !p.is_empty()).into_iter().collect();
        let all: Vec<&String> = words.into_iter().chain(&module).chain(program).chain(&l.args).collect();
        let t = self.task(line(self.os(), &all), &l.cwd, group);
        Ok((Some(t), Some(l)))
    }

    /// What every kind of configuration has: steps before it, and leftovers.
    fn finish(&self, mut t: Task) -> Task {
        for m in self.c.children().filter(|n| n.has_tag_name("method")).flat_map(|m| m.children()) {
            if m.attribute("name") == Some("RunConfigurationTask") && m.attribute("enabled") != Some("false") {
                t.depends_on.extend(m.attribute("run_configuration_name").map(str::to_string));
            }
        }
        t.note_missing(&[]);
        if let Some(m) = leftover(&format!("{} {}", t.command, t.cwd.display())).map(str::to_string) {
            add_warning(&mut t.warning, format!("{m} is a JetBrains macro Kernel does not fill in."));
        }
        t
    }

    fn read(&self, kind: &str) -> Read {
        let os = self.os();
        let root = self.ctx.root;
        match kind {
            "CargoCommandRunConfiguration" => {
                let cwd = self.cwd(self.opt("workingDirectory"));
                let mut words = split_args(&self.opt("command").ok_or("it has no command")?);
                if self.flag("allFeatures") && !words.is_empty() {
                    words.insert(1, "--all-features".into());
                }
                let group = match words.first().map(String::as_str) {
                    Some("run") => TaskGroup::Run,
                    Some("test" | "nextest") => TaskGroup::Test,
                    Some("build" | "check") => TaskGroup::Build,
                    _ => TaskGroup::Other,
                };
                let channel = value(self.c, "channel").map(str::to_lowercase).filter(|c| c != "default");
                words.splice(0..0, channel.map(|c| format!("+{c}")));
                let mut l = self.launch("cargo", "cargo".into(), words, &cwd);
                let trace = value(self.c, "backtrace").map(str::to_lowercase);
                let trace = match trace.as_deref() {
                    Some("short") => Some("1"),
                    Some("full") => Some("full"),
                    _ => None,
                };
                l.env.extend(trace.map(|v| ("RUST_BACKTRACE".to_string(), v.to_string())));
                let env = l.env.clone();
                let (task, launch) = self.both(l, group)?;
                // Only a run starts something a debugger could hold.
                Ok((
                    task.map(|t| Task { env, ..t }),
                    launch.filter(|_| matches!(group, TaskGroup::Run | TaskGroup::Test)),
                ))
            }
            "PythonConfigurationType" => {
                let cwd = self.cwd(self.opt("WORKING_DIRECTORY"));
                let script = self.opt("SCRIPT_NAME").ok_or("it names no script")?;
                let module = self.flag("MODULE_MODE");
                let args = split_args(&self.opt("PARAMETERS").unwrap_or_default());
                let mut l = self.launch("python", if module { String::new() } else { script.clone() }, args, &cwd);
                l.module = module.then_some(script);
                l.runtime = Some(self.python());
                l.runtime_args = split_args(&self.opt("INTERPRETER_OPTIONS").unwrap_or_default());
                self.both(l, TaskGroup::Run)
            }
            "tests" => self.python_tests(),
            "NodeJSConfigurationType" => {
                let cwd = self.cwd(self.attr("working-dir"));
                let args = split_args(&self.attr("application-parameters").unwrap_or_default());
                let mut l = self.launch("node", self.attr("path-to-js-file").ok_or("it names no file")?, args, &cwd);
                let node = self
                    .attr("path-to-node")
                    .or(self.attr("node-interpreter"))
                    .filter(|n| n != "project" && n != "node");
                l.runtime = Some(node.unwrap_or("node".into()));
                l.runtime_args = split_args(&self.attr("node-parameters").unwrap_or_default());
                self.both(l, TaskGroup::Run)
            }
            "js.build_tools.npm" => {
                let dir = self
                    .child("package-json")
                    .and_then(|p| Path::new(&p).parent().map(Path::to_path_buf))
                    .unwrap_or(root.to_path_buf());
                let dir = io::join(root, &dir.to_string_lossy());
                let runner = match self.child("package-manager").as_deref() {
                    Some(m) if ["npm", "pnpm", "yarn", "bun"].contains(&m) => m.to_string(),
                    _ => manifests::runner(&dir).to_string(),
                };
                let verb = self.child("command").unwrap_or("run".into());
                let mut words = vec![runner.clone(), verb];
                let scripts = self.c.children().find(|n| n.has_tag_name("scripts"));
                words.extend(
                    scripts
                        .into_iter()
                        .flat_map(|s| s.children())
                        .filter_map(|s| s.attribute("value"))
                        .map(str::to_string),
                );
                let args = split_args(&self.child("arguments").unwrap_or_default());
                // npm keeps flags for itself unless `--` comes first.
                if !args.is_empty() && runner == "npm" && args[0] != "--" {
                    words.push("--".into());
                }
                words.extend(args);
                let group = guess(&words[1..].join(" ").replacen("run ", "", 1));
                Ok((Some(self.task(line(os, &words), &dir, group)), None))
            }
            "ShConfigurationType" => {
                let cwd = self.cwd(self.opt("SCRIPT_WORKING_DIRECTORY"));
                let command = if value(self.c, "EXECUTE_SCRIPT_FILE") == Some("false") {
                    self.opt("SCRIPT_TEXT").ok_or("its script is empty")?
                } else {
                    let mut words: Vec<String> = self.opt("INTERPRETER_PATH").into_iter().collect();
                    words.extend(split_args(&self.opt("INTERPRETER_OPTIONS").unwrap_or_default()));
                    words.push(self.opt("SCRIPT_PATH").ok_or("it names no script")?);
                    words.extend(split_args(&self.opt("SCRIPT_OPTIONS").unwrap_or_default()));
                    line(os, &words)
                };
                Ok((Some(self.task(command, &cwd, guess(self.name))), None))
            }
            "MAKEFILE_TARGET_RUN_CONFIGURATION" => {
                let m = self.c.children().find(|n| n.has_tag_name("makefile")).ok_or("it names no makefile")?;
                let attr = |k: &str| m.attribute(k).filter(|v| !v.is_empty()).map(|v| self.text(v));
                let file = io::join(root, &attr("filename").ok_or("it names no makefile")?);
                let dir = attr("workingDirectory")
                    .map_or(file.parent().unwrap_or(root).to_path_buf(), |d| io::join(root, &d));
                let mut words = vec!["make".to_string()];
                let usual = ["Makefile", "makefile", "GNUmakefile"].iter().any(|n| dir.join(n) == file);
                if !usual {
                    words.extend(["-f".into(), file.to_string_lossy().into_owned()]);
                }
                let target = attr("target").unwrap_or_default();
                words.extend(target.split_whitespace().map(str::to_string));
                words.extend(split_args(&attr("arguments").unwrap_or_default()));
                let group = if target == "check" { TaskGroup::Test } else { guess(&target) };
                Ok((
                    Some(self.task(
                        line(os, &words),
                        &dir,
                        if group == TaskGroup::Other { guess(self.name) } else { group },
                    )),
                    None,
                ))
            }
            "CMakeRunConfiguration" => self.cmake(),
            "GradleRunConfiguration" => {
                let s = self
                    .c
                    .children()
                    .find(|n| n.has_tag_name("ExternalSystemSettings"))
                    .ok_or("it has no Gradle settings")?;
                let dir = self.cwd(value(s, "externalProjectPath").map(|v| self.text(v)));
                let mut words = vec![manifests::wrapper(&dir, os, "gradlew", "gradle")];
                words.extend(list(s, "taskNames").into_iter().map(|t| self.text(&t)));
                words.extend(split_args(&self.text(value(s, "scriptParameters").unwrap_or_default())));
                let group = goals(&words[1..]);
                Ok((Some(self.task(line(os, &words), &dir, group)), None))
            }
            "MavenRunConfiguration" => {
                let p = self
                    .c
                    .descendants()
                    .find(|n| n.has_tag_name("MavenRunnerParameters"))
                    .ok_or("it has no Maven settings")?;
                let dir = self.cwd(value(p, "workingDirPath").map(|v| self.text(v)));
                let mut words = vec![manifests::wrapper(&dir, os, "mvnw", "mvn")];
                words.extend(list(p, "goals").into_iter().map(|t| self.text(&t)));
                let group = goals(&words[1..]);
                Ok((Some(self.task(line(os, &words), &dir, group)), None))
            }
            "Application" => {
                let main = self.opt("MAIN_CLASS_NAME").ok_or("it names no main class")?;
                let cwd = self.cwd(self.opt("WORKING_DIRECTORY"));
                let params = self.opt("PROGRAM_PARAMETERS").unwrap_or_default();
                let mut l = self.launch("java", main.clone(), split_args(&params), &cwd);
                l.runtime_args = split_args(&self.opt("VM_PARAMETERS").unwrap_or_default());
                // Maven knows the class path and can start any class.
                if root.join("pom.xml").is_file() {
                    let mut words = vec![
                        manifests::wrapper(root, os, "mvnw", "mvn"),
                        "compile".into(),
                        "exec:java".into(),
                        format!("-Dexec.mainClass={main}"),
                    ];
                    if !params.is_empty() {
                        words.push(format!("-Dexec.args={params}"));
                    }
                    let mut t = self.task(line(os, &words), root, TaskGroup::Run);
                    if !l.runtime_args.is_empty() {
                        t = t.warn("The VM options are left out, because Maven starts the class inside itself.");
                    }
                    return Ok((Some(t), Some(l)));
                }
                add_warning(
                    &mut l.warning,
                    "Kernel needs the class path to start this. Use the Gradle run task if the project has one.".into(),
                );
                Ok((None, Some(l)))
            }
            "GoApplicationRunConfiguration" => {
                let cwd = self.cwd(self.child("working_directory"));
                let target = match self.child("kind").as_deref() {
                    Some("FILE") => self.child("filePath"),
                    Some("DIRECTORY") => self.child("directory"),
                    _ => self.child("package"),
                };
                let target =
                    target.or(self.child("filePath")).or(self.child("directory")).ok_or("it names nothing to run")?;
                let mut words = vec!["go".to_string(), "run".into()];
                words.extend(split_args(&self.child("go_parameters").unwrap_or_default()));
                words.push(target.clone());
                let args = split_args(&self.child("parameters").unwrap_or_default());
                words.extend(args.iter().cloned());
                let l = self.launch("go", target, args, &cwd);
                Ok((Some(self.task(line(os, &words), &cwd, TaskGroup::Run)), Some(l)))
            }
            "GoTestRunConfiguration" => {
                let cwd = self.cwd(self.child("working_directory"));
                let target = match self.child("kind").as_deref() {
                    Some("DIRECTORY") => self.child("directory").map(|d| format!("{}/...", d.trim_end_matches('/'))),
                    Some("FILE") => self.child("filePath"),
                    _ => self.child("package"),
                };
                let mut words = vec!["go".to_string(), "test".into(), target.unwrap_or("./...".into())];
                if let Some(p) = self.child("pattern") {
                    words.extend(["-run".into(), p]);
                }
                Ok((Some(self.task(line(os, &words), &cwd, TaskGroup::Test)), None))
            }
            "CompoundRunConfigurationType" => {
                let mut t = self.task(String::new(), root, TaskGroup::Run);
                t.depends_on = self
                    .c
                    .children()
                    .filter(|n| n.has_tag_name("toRun"))
                    .filter_map(|n| n.attribute("name"))
                    .map(str::to_string)
                    .collect();
                if t.depends_on.is_empty() {
                    return Err("it starts nothing".into());
                }
                Ok((Some(t.warn("The IDE starts these at the same time.")), None))
            }
            k => Err(format!("Kernel does not know configurations of type {k}")),
        }
    }

    fn python(&self) -> String {
        let own = self.flag("IS_MODULE_SDK");
        self.opt("SDK_HOME").filter(|_| !own).unwrap_or_else(|| self.ctx.python())
    }

    fn python_tests(&self) -> Read {
        let cwd = self.cwd(self.opt("WORKING_DIRECTORY"));
        // These values are JSON strings inside the XML. The macros go in after
        // that, because a Windows path holds backslashes.
        let json = |k: &str| {
            value(self.c, k)
                .map(|v| self.text(&serde_json::from_str::<String>(v).unwrap_or(v.to_string())))
                .filter(|v| !v.is_empty())
        };
        let target = json("_new_target");
        let is_path = json("_new_targetType").as_deref() == Some("PATH");
        let mut words = vec![self.python(), "-m".into()];
        match self.c.attribute("factoryName") {
            Some("py.test" | "pytest") => {
                words.push("pytest".into());
                match target {
                    Some(t) if is_path => words.push(t),
                    // `tests.test_amp.TestGain.test_db` is a name, not a place.
                    Some(t) => {
                        words.push(pytest_place(&t, &cwd).ok_or(format!("the file that holds {t} was not found"))?)
                    }
                    None => {}
                }
                if let Some(k) = json("_new_keywords") {
                    words.extend(["-k".into(), k]);
                }
            }
            Some("Unittests") => {
                words.push("unittest".into());
                words.extend(target);
            }
            f => return Err(format!("Kernel does not know tests of type {}", f.unwrap_or("none"))),
        }
        words.extend(split_args(&json("_new_additionalArguments").unwrap_or_default()));
        Ok((Some(self.task(line(self.os(), &words), &cwd, TaskGroup::Test)), None))
    }

    fn cmake(&self) -> Read {
        let target = self.attr("TARGET_NAME").or(self.attr("RUN_TARGET_NAME")).ok_or("it names no target")?;
        let config = self.attr("CONFIG_NAME").unwrap_or("Debug".into());
        // CLion's own folder for this profile, so its build is used again.
        let dir = format!("cmake-build-{}", config.to_lowercase().replace(' ', "-"));
        let os = self.os();
        let mut command = format!(
            "cmake -S . -B {} -DCMAKE_BUILD_TYPE={} && cmake --build {}",
            quote(os, &dir),
            quote(os, &config),
            quote(os, &dir)
        );
        if target != "all" {
            command.push_str(&format!(" --target {}", quote(os, &target)));
        }
        let Some(exe) = self.attr("RUN_TARGET_NAME") else {
            return Ok((Some(self.task(command, self.ctx.root, TaskGroup::Build)), None));
        };
        let args = split_args(&self.attr("PROGRAM_PARAMS").unwrap_or_default());
        let full = self.ctx.root.join(&dir).to_string_lossy().into_owned();
        // CLion starts the program in its build folder unless told otherwise.
        let cwd = self.attr("WORKING_DIR").map_or(self.ctx.root.join(&dir), |d| io::join(self.ctx.root, &d));
        let program = if os == Os::Windows { format!("{full}\\{exe}.exe") } else { format!("{full}/{exe}") };
        let l = self.launch("cmake", program.clone(), args.clone(), &cwd);
        let go = quote(os, &cwd.to_string_lossy());
        let cd = if os == Os::Windows { format!("cd /d {go}") } else { format!("cd {go}") };
        let words: Vec<String> = std::iter::once(program).chain(args).collect();
        command.push_str(&format!(" && {cd} && {}", line(os, &words)));
        let mut t = self.task(command, self.ctx.root, TaskGroup::Run);
        let known = io::read_text(&self.ctx.root.join("CMakeLists.txt"))
            .ok()
            .flatten()
            .is_some_and(|text| cmake::programs(&text).contains(&exe));
        if !known {
            t = t.warn(format!(
                "The top CMakeLists.txt does not name {exe}, so the program may be in a folder below {dir}."
            ));
        }
        Ok((Some(t), Some(l)))
    }
}

/// The group of Gradle tasks or Maven goals. `clean package` is a build.
fn goals(words: &[String]) -> TaskGroup {
    words.iter().map(|w| guess(w)).find(|g| *g != TaskGroup::Other).unwrap_or_default()
}

/// `<option name="goals"><list><option value="a"/></list></option>`
pub fn list(n: Node, name: &str) -> Vec<String> {
    let all = option(n, name)
        .into_iter()
        .flat_map(|o| o.descendants())
        .filter(|o| o.has_tag_name("option") && o.attribute("name").is_none());
    all.filter_map(|o| o.attribute("value")).map(str::to_string).collect()
}

/// `pkg.test_amp.TestGain.test_db` as `pkg/test_amp.py::TestGain::test_db`.
fn pytest_place(name: &str, cwd: &Path) -> Option<String> {
    let parts: Vec<&str> = name.split('.').collect();
    (1..=parts.len().min(32)).rev().find_map(|n| {
        let file = format!("{}.py", parts[..n].join("/"));
        cwd.join(&file).is_file().then(|| [&[file.as_str()], &parts[n..]].concat().join("::"))
    })
}

/// A `$Macro$` that nothing replaced.
fn leftover(s: &str) -> Option<&str> {
    let (i, _) = s.match_indices('$').find(|(i, _)| s[i + 1..].starts_with(|c: char| c.is_ascii_alphabetic()))?;
    let end = s[i + 1..].find(|c: char| !c.is_ascii_alphanumeric() && c != '_')?;
    s[i + 1 + end..].starts_with('$').then(|| &s[i..i + end + 2])
}

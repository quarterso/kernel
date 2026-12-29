//! One thing a project knows how to do, as a shell line.

use std::path::{Path, PathBuf};

use crate::shell::{Place, escape, expand};
use crate::{Os, vars};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskSource {
    VsCode,
    JetBrains,
    PackageJson,
    Cargo,
    Makefile,
    Justfile,
    Pyproject,
    CMake,
    Go,
    Gradle,
    Maven,
    /// Another build tool or framework, by the name its tasks begin with.
    Framework(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TaskGroup {
    Build,
    Test,
    Run,
    #[default]
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub name: String,
    /// For `sh -c`, and for `cmd.exe /C` on Windows. Empty when the task only
    /// starts the ones in `depends_on`.
    pub command: String,
    pub cwd: PathBuf,
    /// Added to the environment Kernel runs in.
    pub env: Vec<(String, String)>,
    pub source: TaskSource,
    pub group: TaskGroup,
    /// Names of tasks to finish first. `ProjectSetup::plan` puts them in order.
    pub depends_on: Vec<String>,
    /// Why it may not do what the other editor did.
    pub warning: Option<String>,
}

impl Task {
    pub(crate) fn new(
        source: TaskSource,
        name: impl Into<String>,
        command: impl Into<String>,
        cwd: &Path,
        group: TaskGroup,
    ) -> Task {
        Task {
            name: name.into(),
            command: command.into(),
            cwd: cwd.to_path_buf(),
            env: Vec::new(),
            source,
            group,
            depends_on: Vec::new(),
            warning: None,
        }
    }

    pub(crate) fn warn(mut self, why: impl Into<String>) -> Task {
        add_warning(&mut self.warning, why.into());
        self
    }

    /// What must be filled in before the command can run, such as `file` or
    /// `input:port`.
    pub fn missing(&self) -> Vec<String> {
        let mut out = Vec::new();
        vars::later_in(&self.command, &mut out);
        vars::later_in(&self.cwd.to_string_lossy(), &mut out);
        for (_, v) in &self.env {
            vars::later_in(v, &mut out);
        }
        out
    }

    /// The task with `${name}` filled in, quoted as its place in the line needs.
    pub fn fill(&self, name: &str, value: &str) -> Task {
        self.fill_with(Os::current(), &|n| (n == name).then(|| value.to_string()))
    }

    /// The task for an open file: fills in `${file}`, `${fileDirname}` and the
    /// rest. `root` is the project folder.
    pub fn for_file(&self, file: &Path, root: &Path) -> Task {
        self.fill_with(Os::current(), &|n| vars::file_value(n, file, root))
    }

    pub(crate) fn fill_with(&self, os: Os, value: &dyn Fn(&str) -> Option<String>) -> Task {
        let raw = |s: &str| expand(s, None, &mut |n, _| value(n));
        Task {
            command: expand(&self.command, Some(os), &mut |n, p| {
                let v = value(n)?;
                // Typed text can be several words on purpose. A path is one.
                Some(if p == Place::Bare && n.starts_with("input:") { v } else { escape(os, p, &v) })
            }),
            cwd: PathBuf::from(raw(&self.cwd.to_string_lossy())),
            env: self.env.iter().map(|(k, v)| (k.clone(), raw(v))).collect(),
            ..self.clone()
        }
    }

    /// Says in `warning` what is still missing, with the person's own words for it.
    pub(crate) fn note_missing(&mut self, inputs: &[vars::Input]) {
        for text in missing_text(&self.missing(), inputs) {
            add_warning(&mut self.warning, text);
        }
    }
}

pub(crate) fn missing_text(missing: &[String], inputs: &[vars::Input]) -> Vec<String> {
    let mut out = Vec::new();
    for m in missing {
        out.push(if let Some(id) = m.strip_prefix("input:") {
            match inputs.iter().find(|i| i.id == id).map(|i| i.description.trim_end_matches(['.', ':'])) {
                Some(d) if !d.is_empty() => format!("Needs a value: {d} (${{{m}}})."),
                _ => format!("Needs a value for ${{{m}}}."),
            }
        } else if let Some(c) = m.strip_prefix("command:") {
            format!("Needs the answer of the extension command {c}, which Kernel does not have.")
        } else if vars::file_value(m, Path::new("a"), Path::new("")).is_some() {
            "Needs an open file.".to_string()
        } else {
            format!("Needs a value for ${{{m}}}.")
        });
    }
    out.dedup();
    out
}

pub(crate) fn add_warning(to: &mut Option<String>, why: String) {
    match to {
        Some(w) if w.contains(&why) => {}
        Some(w) => {
            w.push(' ');
            w.push_str(&why);
        }
        None => *to = Some(why),
    }
}

/// The group a name suggests, for sources that do not say. The first word that
/// means something decides, so `build:test` is a build.
pub(crate) fn guess(name: &str) -> TaskGroup {
    for word in name.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        match word {
            // `clean_all` builds nothing.
            "clean" | "clear" => return TaskGroup::Other,
            "build" | "compile" | "package" | "bundle" | "assemble" | "all" => return TaskGroup::Build,
            "test" | "tests" | "spec" | "pytest" | "ctest" => return TaskGroup::Test,
            "run" | "start" | "serve" | "server" | "dev" | "launch" => return TaskGroup::Run,
            _ => {}
        }
    }
    TaskGroup::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filling_in_a_file() {
        let mut t = Task::new(
            TaskSource::VsCode,
            "c",
            "gcc ${file} -o \"${fileDirname}/${fileBasenameNoExtension}\" -D'X=${input:x}' ${input:x}",
            Path::new("/p"),
            TaskGroup::Build,
        );
        t.env.push(("F".into(), "${relativeFile}".into()));
        assert_eq!(t.missing(), ["file", "fileDirname", "fileBasenameNoExtension", "input:x", "relativeFile"]);
        let f = t.for_file(Path::new("/p/my src/a$1.c"), Path::new("/p"));
        assert_eq!(f.missing(), ["input:x"]);
        assert_eq!(f.env[0].1, "my src/a$1.c");
        let unix = t.fill_with(Os::Linux, &|n| vars::file_value(n, Path::new("/p/my src/a$1.c"), Path::new("/p")));
        assert_eq!(unix.command, "gcc '/p/my src/a$1.c' -o \"/p/my src/a\\$1\" -D'X=${input:x}' ${input:x}");
        let win = t.fill_with(Os::Windows, &|n| vars::file_value(n, Path::new("/p/my src/a$1.c"), Path::new("/p")));
        assert_eq!(win.command, "gcc \"/p/my src/a$1.c\" -o \"/p/my src/a$1\" -D'X=${input:x}' ${input:x}");
        // What is filled in is not looked at again.
        assert_eq!(
            t.fill_with(Os::Linux, &|n| (n == "input:x").then(|| "a ${file}".into()))
                .command
                .matches("a ${file}")
                .count(),
            2
        );
    }

    #[test]
    fn file_values() {
        let v = |n: &str| file_value(n, "/p/src/a.test.ts");
        fn file_value(n: &str, f: &str) -> String {
            vars::file_value(n, Path::new(f), Path::new("/p")).unwrap()
        }
        assert_eq!(
            [
                v("relativeFile"),
                v("relativeFileDirname"),
                v("fileExtname"),
                v("fileBasenameNoExtension"),
                v("fileDirnameBasename")
            ],
            ["src/a.test.ts", "src", ".ts", "a.test", "src"]
        );
        assert_eq!(file_value("relativeFileDirname", "/p/a.c"), ".");
        assert_eq!(file_value("relativeFile", "/q/a.c"), "/q/a.c");
    }

    #[test]
    fn guesses() {
        assert_eq!(
            ["npm: build:test", "make: unit_tests", "start", "lint", "test:build", "clean_all"].map(guess),
            [TaskGroup::Build, TaskGroup::Test, TaskGroup::Run, TaskGroup::Other, TaskGroup::Test, TaskGroup::Other]
        );
    }
}

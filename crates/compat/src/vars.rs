//! `${workspaceFolder}` and its family.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::shell::{Place, escape, expand};
use crate::{Os, io, settings};

/// A value the project asks the person for: `${input:id}`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Input {
    pub id: String,
    pub description: String,
    pub default: Option<String>,
    /// The choices, when it is a pick list.
    pub options: Vec<String>,
}

pub fn inputs(v: &Value) -> Vec<Input> {
    let all = v.get("inputs").and_then(Value::as_array).into_iter().flatten();
    all.filter_map(|i| {
        let text = |k: &str| i.get(k).and_then(Value::as_str).map(str::to_string);
        let options = i.get("options").and_then(Value::as_array).into_iter().flatten();
        Some(Input {
            id: text("id")?,
            description: text("description").unwrap_or_default(),
            default: text("default"),
            options: options
                .filter_map(|o| o.as_str().or_else(|| o.get("value")?.as_str()))
                .map(str::to_string)
                .collect(),
        })
    })
    .collect()
}

/// Everything known when a project loads.
pub struct Ctx<'a> {
    pub os: Os,
    pub root: &'a Path,
    /// Name and path of each folder of a workspace.
    pub folders: &'a [(String, PathBuf)],
    pub env: &'a BTreeMap<String, String>,
    pub home: Option<&'a Path>,
    pub layers: Vec<&'a Value>,
}

/// Names whose value is known only when the command runs.
pub fn is_later(name: &str) -> bool {
    const NAMES: [&str; 13] = [
        "file",
        "fileWorkspaceFolder",
        "relativeFile",
        "relativeFileDirname",
        "fileBasename",
        "fileBasenameNoExtension",
        "fileDirname",
        "fileExtname",
        "fileDirnameBasename",
        "selectedText",
        "lineNumber",
        "columnNumber",
        "defaultBuildTask",
    ];
    NAMES.contains(&name) || name.starts_with("input:") || name.starts_with("command:")
}

/// The later names that stand in a text, once each.
pub fn later_in(text: &str, found: &mut Vec<String>) {
    expand(text, None, &mut |n, _| {
        if is_later(n) && !found.iter().any(|f| f == n) {
            found.push(n.to_string());
        }
        None
    });
}

/// The value of one of the `${file...}` names. `root` is the project folder.
pub fn file_value(name: &str, file: &Path, root: &Path) -> Option<String> {
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let dir = file.parent().unwrap_or(Path::new(""));
    // A file outside the project is named in full, as VS Code does.
    let rel = |p: &Path| {
        text(p.strip_prefix(root).ok().filter(|r| !r.as_os_str().is_empty()).unwrap_or(if p == root {
            Path::new(".")
        } else {
            p
        }))
    };
    Some(match name {
        "file" => text(file),
        "fileWorkspaceFolder" => text(root),
        "relativeFile" => rel(file),
        "relativeFileDirname" => rel(dir),
        "fileBasename" => io::file_name(file),
        "fileBasenameNoExtension" => io::file_stem(file),
        "fileDirname" => text(dir),
        "fileExtname" => file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default(),
        "fileDirnameBasename" => io::file_name(dir),
        _ => return None,
    })
}

impl Ctx<'_> {
    /// A path, an argument or a variable's value.
    pub fn raw(&self, text: &str, warn: &mut Vec<String>) -> String {
        expand(text, None, &mut |n, p| self.value(n, p, warn))
    }

    /// A shell line. Paths are quoted where the line did not do it.
    pub fn line(&self, text: &str, warn: &mut Vec<String>) -> String {
        expand(text, Some(self.os), &mut |n, p| self.value(n, p, warn))
    }

    fn value(&self, name: &str, place: Place, warn: &mut Vec<String>) -> Option<String> {
        let path = |p: &Path| Some(escape(self.os, place, &p.to_string_lossy()));
        // A variable can hold several words on purpose, so it is not quoted.
        let words = |v: &str| Some(if place == Place::Bare { v.to_string() } else { escape(self.os, place, v) });
        let slash = if self.os == Os::Windows { "\\" } else { "/" };
        match name {
            // `workspaceRoot` is the old name.
            "workspaceFolder" | "workspaceRoot" | "cwd" => return path(self.root),
            "workspaceFolderBasename" | "workspaceRootFolderName" => return path(Path::new(&io::file_name(self.root))),
            "userHome" => return self.home.and_then(path),
            "pathSeparator" | "/" => return Some(slash.to_string()),
            "command:python.interpreterPath" => return path(Path::new(&self.python())),
            _ => {}
        }
        let (kind, arg) = name.split_once(':')?;
        match kind {
            "workspaceFolder" => match self.folders.iter().find(|(n, _)| n == arg) {
                Some((_, p)) => path(p),
                None => {
                    warn.push(format!("There is no folder named \"{arg}\" in this workspace."));
                    None
                }
            },
            "env" => match self.env_var(arg) {
                Some(v) => words(v),
                None => {
                    warn.push(format!("The environment variable {arg} is not set."));
                    Some(String::new())
                }
            },
            "config" => match self.layers.iter().rev().find_map(|v| settings::get(v, arg)) {
                Some(Value::String(s)) if !s.contains("${") => words(s),
                Some(v @ (Value::Number(_) | Value::Bool(_))) => words(&v.to_string()),
                _ => {
                    warn.push(format!("The setting {arg} has no value here."));
                    None
                }
            },
            _ => None,
        }
    }

    pub fn env_var(&self, name: &str) -> Option<&String> {
        // Windows does not care about the case of a variable's name.
        self.env.get(name).or_else(|| {
            (self.os == Os::Windows)
                .then(|| self.env.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))
                .flatten()
        })
    }

    /// The Python to use: the one set, then the project's own environment, then
    /// the one on the path.
    pub fn python(&self) -> String {
        let set = ["python.defaultInterpreterPath", "python.pythonPath"];
        if let Some(p) = set.iter().find_map(|k| self.layers.iter().rev().find_map(|v| settings::get_str(v, k))) {
            let p = expand(&p, None, &mut |n, _| match n {
                "workspaceFolder" | "workspaceRoot" => Some(self.root.to_string_lossy().into_owned()),
                "userHome" => self.home.map(|h| h.to_string_lossy().into_owned()),
                _ => None,
            });
            if !p.contains("${") {
                let full = io::join(self.root, &p);
                return if p.contains(['/', '\\']) { full.to_string_lossy().into_owned() } else { p };
            }
        }
        python_in(self.root, self.os)
    }
}

/// The interpreter of a virtual environment in the folder, or the system's.
pub fn python_in(root: &Path, os: Os) -> String {
    let exe = if os == Os::Windows { "Scripts/python.exe" } else { "bin/python" };
    let own = [".venv", "venv", "env"].iter().map(|d| root.join(d).join(exe)).find(|p| p.is_file());
    let plain = if os == Os::Windows { "python" } else { "python3" };
    own.map_or(plain.to_string(), |p| p.to_string_lossy().into_owned())
}

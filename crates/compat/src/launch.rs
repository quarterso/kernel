//! Ways to start the program: `launch.json` and JetBrains run configurations.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::shell::{self, split_args};
use crate::task::{TaskSource, add_warning, missing_text};
use crate::vars::{self, Ctx};
use crate::{Os, io, vscode};

#[derive(Debug, Clone, PartialEq)]
pub struct Launch {
    pub name: String,
    /// The debugger's own word: `debugpy`, `node`, `cppdbg`, `lldb`, `go`, or
    /// `java`, `cargo`, `python`, `cmake` from a JetBrains IDE.
    pub kind: String,
    /// The file to start. Empty when `module` or `runtime` says it all.
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub source: TaskSource,
    /// A Python module, for `python -m`.
    pub module: Option<String>,
    /// The interpreter, when the file names one.
    pub runtime: Option<String>,
    pub runtime_args: Vec<String>,
    /// The task to finish first.
    pub pre_task: Option<String>,
    /// A `.env` file to read variables from. It is named, not read, because
    /// such files hold secrets.
    pub env_file: Option<PathBuf>,
    pub warning: Option<String>,
}

impl Launch {
    pub(crate) fn new(
        source: TaskSource,
        name: &str,
        kind: &str,
        program: String,
        args: Vec<String>,
        cwd: &Path,
    ) -> Launch {
        Launch {
            name: name.to_string(),
            kind: kind.to_string(),
            program,
            args,
            cwd: cwd.to_path_buf(),
            env: Vec::new(),
            source,
            module: None,
            runtime: None,
            runtime_args: Vec::new(),
            pre_task: None,
            env_file: None,
            warning: None,
        }
    }

    /// What must be filled in first, such as `file` or `input:port`.
    pub fn missing(&self) -> Vec<String> {
        let mut out = Vec::new();
        let cwd = self.cwd.to_string_lossy();
        let texts =
            [self.program.as_str(), &cwd].into_iter().chain(self.module.as_deref()).chain(self.runtime.as_deref());
        for t in texts
            .chain(self.args.iter().chain(&self.runtime_args).map(String::as_str))
            .chain(self.env.iter().map(|(_, v)| v.as_str()))
        {
            vars::later_in(t, &mut out);
        }
        out
    }

    /// The launch with `${name}` filled in.
    pub fn fill(&self, name: &str, value: &str) -> Launch {
        self.fill_with(&|n| (n == name).then(|| value.to_string()))
    }

    /// The launch for an open file. `root` is the project folder.
    pub fn for_file(&self, file: &Path, root: &Path) -> Launch {
        self.fill_with(&|n| vars::file_value(n, file, root))
    }

    fn fill_with(&self, value: &dyn Fn(&str) -> Option<String>) -> Launch {
        let raw = |s: &str| shell::expand(s, None, &mut |n, _| value(n));
        let all = |v: &[String]| v.iter().map(|s| raw(s)).collect::<Vec<_>>();
        Launch {
            program: raw(&self.program),
            args: all(&self.args),
            cwd: PathBuf::from(raw(&self.cwd.to_string_lossy())),
            env: self.env.iter().map(|(k, v)| (k.clone(), raw(v))).collect(),
            module: self.module.as_deref().map(raw),
            runtime: self.runtime.as_deref().map(raw),
            runtime_args: all(&self.runtime_args),
            ..self.clone()
        }
    }

    /// A shell line that starts the program without a debugger, or why not.
    pub fn command(&self) -> Result<String, String> {
        self.command_for(Os::current())
    }

    pub fn command_for(&self, os: Os) -> Result<String, String> {
        let missing = self.missing();
        if !missing.is_empty() {
            return Err(missing_text(&missing, &[]).join(" "));
        }
        let mut words: Vec<String> = Vec::new();
        let runtime = |or: &str| self.runtime.clone().unwrap_or(or.to_string());
        match self.kind.as_str() {
            "python" | "debugpy" => {
                words.push(runtime(if os == Os::Windows { "python" } else { "python3" }));
                words.extend(self.runtime_args.iter().cloned());
                if let Some(m) = &self.module {
                    words.extend(["-m".into(), m.clone()]);
                }
            }
            "node" | "pwa-node" => {
                words.push(runtime("node"));
                words.extend(self.runtime_args.iter().cloned());
            }
            "coreclr" | "dotnet" if self.program.ends_with(".dll") => words.push("dotnet".into()),
            "go" => {
                let verb = match self.runtime.as_deref() {
                    Some("exec") => None,
                    Some("test") => Some("test"),
                    _ => Some("run"),
                };
                words.extend(verb.into_iter().flat_map(|v| ["go".to_string(), v.to_string()]));
            }
            "cppdbg" | "cppvsdbg" | "lldb" | "lldb-dap" | "codelldb" | "gdb" | "cargo" | "cmake" | "coreclr"
            | "dotnet" => {}
            "java" => {
                return Err(format!("Starting {} needs the class path, which only the build tool knows.", self.program));
            }
            "chrome" | "msedge" | "firefox" | "pwa-chrome" | "pwa-msedge" => {
                return Err(format!("This opens {} in a browser.", self.program));
            }
            k => return Err(format!("Kernel does not know how to start a \"{k}\" configuration.")),
        }
        if !self.program.is_empty() {
            words.push(self.program.clone());
        }
        words.extend(self.args.iter().cloned());
        if words.is_empty() {
            return Err("It names no program.".into());
        }
        Ok(shell::line(os, &words))
    }
}

pub fn read(file: &Value, ctx: &Ctx, from: &str, notes: &mut Vec<String>) -> Vec<Launch> {
    let list = match file.get("configurations") {
        Some(Value::Array(l)) => l,
        None if file.is_null() || file.is_object() => return Vec::new(),
        _ => {
            notes.push(format!("Skipped {from}: it holds no list of configurations."));
            return Vec::new();
        }
    };
    let inputs = vars::inputs(file);
    let mut out = Vec::new();
    for (i, c) in list.iter().enumerate() {
        let Some(c) = c.as_object() else {
            notes.push(format!("Skipped configuration {} in {from}: it is not an object.", i + 1));
            continue;
        };
        let c = vscode::for_os(c, ctx.os, false);
        let name = c.get("name").and_then(Value::as_str).map_or(format!("{}", i + 1), str::to_string);
        match one(&name, &c, ctx) {
            Ok(mut l) => {
                for t in missing_text(&l.missing(), &inputs) {
                    add_warning(&mut l.warning, t);
                }
                out.push(l);
            }
            Err(why) => notes.push(format!("Skipped \"{name}\" in {from}: {why}.")),
        }
    }
    for c in file.get("compounds").and_then(Value::as_array).into_iter().flatten() {
        let name = c.get("name").and_then(Value::as_str).unwrap_or("without a name");
        notes.push(format!("Skipped \"{name}\" in {from}: it starts several configurations at once."));
    }
    out
}

fn one(name: &str, c: &Map<String, Value>, ctx: &Ctx) -> Result<Launch, String> {
    let mut warn = Vec::new();
    let text = |k: &str| c.get(k).and_then(Value::as_str);
    let kind = text("type").ok_or("it has no type")?;
    if text("request") == Some("attach") {
        return Err("it attaches to a program that already runs".into());
    }
    let mut path = |k: &str| text(k).filter(|s| !s.is_empty()).map(|s| ctx.raw(s, &mut warn));
    let program = path("program")
        .or_else(|| path("mainClass"))
        .or_else(|| path("url"))
        .or_else(|| path("file"))
        .unwrap_or_default();
    let module = path("module");
    let cwd = path("cwd").map_or(ctx.root.to_path_buf(), |p| io::join(ctx.root, &p));
    let env_file = path("envFile").map(|p| io::join(ctx.root, &p));
    let python = matches!(kind, "python" | "debugpy");
    let mut runtime = match (python, kind) {
        (true, _) => path("python").or_else(|| path("pythonPath")).or_else(|| Some(ctx.python())),
        // For Go the mode says whether to build, test or start a file as it is.
        (_, "go") => path("mode"),
        _ => path("runtimeExecutable"),
    };
    let list = |k: &str, warn: &mut Vec<String>| -> Result<Vec<String>, String> {
        match c.get(k) {
            None | Some(Value::Null) => Ok(Vec::new()),
            // Some debuggers take one string and split it.
            Some(Value::String(s)) => Ok(split_args(&ctx.raw(s, warn))),
            Some(Value::Array(a)) => a
                .iter()
                .map(|v| match v {
                    Value::String(s) => Ok(ctx.raw(s, warn)),
                    Value::Number(_) | Value::Bool(_) => Ok(v.to_string()),
                    _ => Err(format!("\"{k}\" holds something that is not text")),
                })
                .collect(),
            Some(_) => Err(format!("\"{k}\" is not a list")),
        }
    };
    let mut args = list("args", &mut warn)?;
    let runtime_args = list(if python { "pythonArgs" } else { "runtimeArgs" }, &mut warn)?;
    let mut env = vscode::env(c.get("env"), ctx, &mut warn);
    // The C++ debugger writes `[{"name": ..., "value": ...}]`.
    for e in c.get("environment").and_then(Value::as_array).into_iter().flatten() {
        if let (Some(k), Some(v)) = (e.get("name").and_then(Value::as_str), e.get("value").and_then(Value::as_str)) {
            env.push((k.to_string(), ctx.raw(v, &mut warn)));
        }
    }
    let (mut kind, mut program) = (kind, program);
    if program.is_empty() && module.is_none() {
        // CodeLLDB can name a Cargo build in place of the program it makes.
        let cargo = c.get("cargo").and_then(|c| c.get("args")).and_then(Value::as_array);
        if let Some(a) = cargo {
            let mut words: Vec<String> = a.iter().filter_map(Value::as_str).map(str::to_string).collect();
            let test = words.iter().any(|w| w == "test" || w == "--lib");
            words.retain(|w| !matches!(w.as_str(), "build" | "test" | "run" | "--no-run"));
            words.insert(0, if test { "test" } else { "run" }.into());
            if !args.is_empty() {
                words.push("--".into());
                words.append(&mut args);
            }
            (kind, program, args) = ("cargo", "cargo".into(), words);
        } else if runtime.is_none() || python || kind == "go" {
            return Err("it names no program".into());
        }
    }
    if kind == "go" && runtime.as_deref() == Some("test") {
        program = program.trim_end_matches('/').to_string();
    }
    if runtime.as_deref() == Some("") {
        runtime = None;
    }
    let mut l = Launch::new(TaskSource::VsCode, name, kind, program, args, &cwd);
    l.env = env;
    l.module = module;
    l.runtime = runtime;
    l.runtime_args = runtime_args;
    l.pre_task = text("preLaunchTask").map(str::to_string);
    if let Some(f) = &env_file {
        warn.push(format!("Variables in {} are not read.", f.display()));
    }
    l.env_file = env_file;
    for w in warn {
        add_warning(&mut l.warning, w);
    }
    Ok(l)
}

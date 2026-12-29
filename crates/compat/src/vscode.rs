//! `.vscode/tasks.json`, or the `tasks` part of a `.code-workspace` file.

use std::path::Path;

use serde_json::{Map, Value};

use crate::shell::{self, Place, caret, expand, quote, quote_with_variables};
use crate::task::{Task, TaskGroup, TaskSource, add_warning, guess};
use crate::vars::{self, Ctx};
use crate::{Os, io, manifests};

/// The entry with its `windows`, `osx` or `linux` part laid over it.
pub fn for_os(v: &Map<String, Value>, os: Os, deep: bool) -> Map<String, Value> {
    let mut out = v.clone();
    let parts = [("windows", Os::Windows), ("osx", Os::Mac), ("linux", Os::Linux)];
    let mine = parts.map(|(k, o)| (out.remove(k), o)).into_iter().find(|(_, o)| *o == os).and_then(|(v, _)| v);
    if let Some(Value::Object(over)) = mine {
        lay(&mut out, over, deep);
    }
    out
}

fn lay(base: &mut Map<String, Value>, over: Map<String, Value>, deep: bool) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(Value::Object(b)), Value::Object(o)) if deep => lay(b, o, deep),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

pub fn read(file: &Value, ctx: &Ctx, from: &str, notes: &mut Vec<String>) -> Vec<Task> {
    let Some(file) = file.as_object() else {
        if !file.is_null() {
            notes.push(format!("Skipped {from}: it does not hold an object."));
        }
        return Vec::new();
    };
    // Settings at the top of the file hold for every task in it.
    let mut shared = for_os(file, ctx.os, true);
    let list = match shared.remove("tasks") {
        Some(Value::Array(l)) => l,
        None => Vec::new(),
        Some(_) => {
            notes.push(format!("Skipped {from}: \"tasks\" is not a list."));
            return Vec::new();
        }
    };
    shared.retain(|k, _| matches!(k.as_str(), "command" | "args" | "options" | "type"));
    if file.get("version").and_then(Value::as_str) == Some("0.1.0") {
        notes.push(format!("{from} is in the old 0.1.0 format. Tasks that name no command of their own may differ."));
    }
    let inputs = vars::inputs(&Value::Object(file.clone()));
    let mut out: Vec<(bool, Task)> = Vec::new();
    for (i, t) in list.iter().enumerate() {
        let Some(t) = t.as_object() else {
            notes.push(format!("Skipped task {} in {from}: it is not an object.", i + 1));
            continue;
        };
        let mut v = shared.clone();
        lay(&mut v, for_os(t, ctx.os, true), true);
        match one(&v, ctx) {
            Ok((first, mut task)) => {
                task.note_missing(&inputs);
                out.push((first, task));
            }
            Err(why) => {
                let name = label(&v).unwrap_or_else(|| format!("{}", i + 1));
                notes.push(format!("Skipped task \"{name}\" in {from}: {why}."));
            }
        }
    }
    // The default task of a group comes first, so "Run Build" finds it.
    out.sort_by_key(|(first, _)| !first);
    out.into_iter().map(|(_, t)| t).collect()
}

fn str_of<'a>(v: &'a Map<String, Value>, k: &str) -> Option<&'a str> {
    v.get(k)?.as_str()
}

fn label(v: &Map<String, Value>) -> Option<String> {
    str_of(v, "label").or(str_of(v, "taskName")).map(str::to_string)
}

/// The task, and whether it is the default of its group.
fn one(v: &Map<String, Value>, ctx: &Ctx) -> Result<(bool, Task), String> {
    let os = ctx.os;
    let mut warn = Vec::new();
    let options = v.get("options").and_then(Value::as_object);
    let option = |k: &str| options.and_then(|o| o.get(k));

    let mut cwd = match option("cwd").and_then(Value::as_str) {
        Some(c) => io::join(ctx.root, &ctx.raw(c, &mut warn)),
        None => ctx.root.to_path_buf(),
    };
    let kind = str_of(v, "type").unwrap_or("shell");
    let arg = |k: &str| str_of(v, k).map(|s| ctx.raw(s, &mut Vec::new()));
    let mut name = label(v);
    let command = match kind {
        "npm" => {
            let script = arg("script").ok_or("it names no script")?;
            if let Some(p) = arg("path") {
                cwd = io::join(ctx.root, &p);
            }
            let path = str_of(v, "path").map(|p| format!(" - {}", p.trim_end_matches('/'))).unwrap_or_default();
            name.get_or_insert(format!("npm: {script}{path}"));
            let npm = manifests::runner(&cwd);
            if script == "install" { format!("{npm} install") } else { format!("{npm} run {}", quote(os, &script)) }
        }
        "typescript" => {
            let config = arg("tsconfig").unwrap_or("tsconfig.json".into());
            let watch = str_of(v, "option") == Some("watch");
            name.get_or_insert(format!("tsc: {} - {config}", if watch { "watch" } else { "build" }));
            format!("npx tsc -p {}{}", quote(os, &config), if watch { " --watch" } else { "" })
        }
        "gulp" | "grunt" | "jake" => {
            let task = arg("task").ok_or("it names no task")?;
            name.get_or_insert(format!("{kind}: {task}"));
            format!("npx {kind} {}", quote(os, &task))
        }
        "cargo" | "go" => {
            let mut words = vec![kind.to_string(), arg("command").ok_or("it names no command")?];
            for a in args(v)? {
                words.push(ctx.raw(&a.text, &mut warn));
            }
            let line = shell::line(os, &words);
            name.get_or_insert(line.clone());
            line
        }
        // `cppbuild` is what the C/C++ extension writes for "build this file".
        "shell" | "process" | "cppbuild" => {
            let line = plain(v, ctx, kind == "shell", option("shell"), &mut warn)?;
            name.get_or_insert(line.clone());
            line
        }
        other => return Err(format!("tasks of type \"{other}\" come from an extension Kernel does not have")),
    };

    let depends_on = depends(v.get("dependsOn"));
    if command.is_empty() && depends_on.is_empty() {
        return Err("it has no command".into());
    }
    let name = name.filter(|n| !n.is_empty()).ok_or("it has no name")?;
    let (group, first) = match v.get("group") {
        Some(Value::String(g)) => (g.as_str(), false),
        Some(Value::Object(g)) => {
            (str_of(g, "kind").unwrap_or(""), g.get("isDefault").is_some_and(|d| d == true || d.is_string()))
        }
        _ => ("", false),
    };
    let flag = |k: &str| v.get(k) == Some(&Value::Bool(true));
    let group = match group {
        "build" => TaskGroup::Build,
        "test" => TaskGroup::Test,
        _ if flag("isBuildCommand") => TaskGroup::Build,
        _ if flag("isTestCommand") => TaskGroup::Test,
        _ => guess(&name),
    };
    let mut task = Task::new(TaskSource::VsCode, name, command, &cwd, group);
    task.depends_on = depends_on;
    task.env = env(option("env"), ctx, &mut warn);
    for w in warn {
        add_warning(&mut task.warning, w);
    }
    Ok((first, task))
}

/// An object of variables. `null` would unset one, which Kernel cannot pass on.
pub fn env(v: Option<&Value>, ctx: &Ctx, warn: &mut Vec<String>) -> Vec<(String, String)> {
    let all = v.and_then(Value::as_object).into_iter().flatten();
    all.filter_map(|(k, v)| {
        let text = match v {
            Value::String(s) => ctx.raw(s, warn),
            Value::Number(_) | Value::Bool(_) => v.to_string(),
            _ => return None,
        };
        Some((k.clone(), text))
    })
    .collect()
}

fn depends(v: Option<&Value>) -> Vec<String> {
    let name = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        // `{"type": "npm", "script": "build"}` goes by the name VS Code gives it.
        Value::Object(o) => match (str_of(o, "type"), str_of(o, "script").or(str_of(o, "task"))) {
            (Some(t), Some(s)) => Some(format!("{t}: {s}")),
            _ => None,
        },
        _ => None,
    };
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(name).collect(),
        Some(v) => name(v).into_iter().collect(),
        None => Vec::new(),
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Quoting {
    /// Quoted only if it has a space outside quotes of its own.
    IfNeeded,
    Escape,
    Strong,
    Weak,
}

struct Arg {
    text: String,
    quoting: Quoting,
}

/// An argument is text, or `{"value": ..., "quoting": ...}`.
fn arg_of(v: &Value) -> Option<Arg> {
    let text = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(v.to_string()),
        // The parts of a list are joined by spaces.
        Value::Array(a) => Some(a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
        _ => None,
    };
    if let Some(o) = v.as_object() {
        let quoting = match str_of(o, "quoting") {
            Some("escape") => Quoting::Escape,
            Some("weak") => Quoting::Weak,
            _ => Quoting::Strong,
        };
        return Some(Arg { text: text(o.get("value")?)?, quoting });
    }
    Some(Arg { text: text(v)?, quoting: Quoting::IfNeeded })
}

fn args(v: &Map<String, Value>) -> Result<Vec<Arg>, String> {
    match v.get("args") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(a)) => a.iter().map(|x| arg_of(x).ok_or(format!("the argument {x} is not text"))).collect(),
        Some(_) => Err("\"args\" is not a list".into()),
    }
}

/// `command` and `args` as one line, quoted the way VS Code quotes them.
fn plain(
    v: &Map<String, Value>,
    ctx: &Ctx,
    is_shell: bool,
    shell: Option<&Value>,
    warn: &mut Vec<String>,
) -> Result<String, String> {
    let os = ctx.os;
    let Some(command) = v.get("command") else { return Ok(String::new()) };
    let command = arg_of(command).ok_or("\"command\" is not text")?;
    let args = args(v)?;
    if command.text.trim().is_empty() {
        return Ok(String::new());
    }
    // A process gets its words as they are, so no shell may read them.
    if !is_shell {
        let words: Vec<String> = std::iter::once(&command).chain(&args).map(|a| ctx.raw(&a.text, warn)).collect();
        return Ok(shell::line(os, &words));
    }
    let line = if args.is_empty() && command.quoting == Quoting::IfNeeded {
        ctx.line(&command.text, warn)
    } else {
        // VS Code would quote `npm run` as one word here and fail. Splitting it
        // is right unless the spaces come from a path.
        if command.quoting == Quoting::IfNeeded
            && command.text.contains(' ')
            && !command.text.contains(['/', '\\', '"', '\''])
        {
            let words = command.text.split_whitespace().collect::<Vec<_>>().join(" ");
            std::iter::once(ctx.line(&words, warn))
                .chain(args.iter().map(|a| word(a, ctx, warn)))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            std::iter::once(&command).chain(&args).map(|a| word(a, ctx, warn)).collect::<Vec<_>>().join(" ")
        }
    };
    if let Some(exe) = shell.and_then(|s| s.get("executable")).and_then(Value::as_str) {
        let given = shell.and_then(|s| s.get("args")).and_then(Value::as_array);
        return Ok(in_shell(&ctx.raw(exe, warn), given, &line, os));
    }
    Ok(shell::fix_program(os, &line))
}

fn word(a: &Arg, ctx: &Ctx, warn: &mut Vec<String>) -> String {
    let os = ctx.os;
    let text = ctx.raw(&a.text, warn);
    match a.quoting {
        Quoting::IfNeeded if needs_quotes(&text, os) => quote_with_variables(os, &text),
        // `*.c` and `$HOME` are meant for the shell. A file's path is not.
        Quoting::IfNeeded => text,
        Quoting::Weak if os != Os::Windows => format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\"")),
        // On Windows every quote is a double quote.
        Quoting::Strong | Quoting::Weak if !text.contains(['\'', '"']) => {
            let q = if os == Os::Windows { '"' } else { '\'' };
            let end = if os == Os::Windows && text.ends_with('\\') { "\\" } else { "" };
            format!("{q}{text}{end}{q}")
        }
        _ => quote(os, &text),
    }
}

/// VS Code's rule: a space outside quotes, or a quote that never closes.
fn needs_quotes(s: &str, os: Os) -> bool {
    let mut open = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (open, c) {
            (Some(q), c) if c == q => open = None,
            (Some(_), _) => {}
            (None, '\\') if os != Os::Windows => {
                chars.next();
            }
            (None, '"') => open = Some(c),
            (None, '\'') if os != Os::Windows => open = Some(c),
            (None, ' ') => return true,
            _ => {}
        }
    }
    open.is_some() || s.is_empty()
}

/// The line handed to the shell the task asks for.
fn in_shell(exe: &str, args: Option<&Vec<Value>>, line: &str, os: Os) -> String {
    let name = exe.rsplit(['/', '\\']).next().unwrap_or(exe).to_lowercase();
    let name = name.trim_end_matches(".exe");
    let ours = if os == Os::Windows { "cmd" } else { "sh" };
    if name == ours && args.is_none_or(Vec::is_empty) {
        return shell::fix_program(os, line);
    }
    let defaults: &[&str] = match name {
        "cmd" => &["/d", "/c"],
        "powershell" | "pwsh" => &["-Command"],
        _ => &["-c"],
    };
    let mut words = vec![exe];
    match args.filter(|a| !a.is_empty()) {
        Some(a) => words.extend(a.iter().filter_map(Value::as_str)),
        None => words.extend(defaults),
    }
    // `cmd.exe` takes the line as it is, between two quotes.
    if os == Os::Windows && name == "cmd" {
        return format!("{} {}", shell::line(os, &words), caret(&format!("\"{line}\"")));
    }
    // Quoting the line hides its bare places, so a path that comes later gets
    // quotes of its own here.
    let line = expand(line, Some(os), &mut |n, p| {
        (p == Place::Bare && vars::file_value(n, Path::new("a"), Path::new("")).is_some())
            .then(|| format!("\"${{{n}}}\""))
    });
    format!("{} {}", shell::line(os, &words), quote(os, &line))
}

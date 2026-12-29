//! Tasks from the build files a project has: what its own tools can do, with
//! no editor involved.

use std::collections::HashSet;
use std::path::Path;

use serde_json::Value;
use toml::Table;

use crate::shell::{program, quote};
use crate::task::{Task, TaskGroup, TaskSource, guess};
use crate::{Os, cargo, cmake, frameworks, io, jsonc, vars};

/// Reads one kind of build file: its name, its text and where notes go.
type Reader<'a> = &'a mut dyn FnMut(&str, &str, &mut Vec<String>) -> Vec<Task>;

pub fn tasks(root: &Path, os: Os, notes: &mut Vec<String>) -> Vec<Task> {
    let mut out = Vec::new();
    let (more, drives_cmake) = frameworks::tasks(root, os);
    let mut with = |names: &[&str], f: Reader| {
        for n in names {
            match io::read_text(&root.join(n)) {
                Ok(Some(text)) => {
                    out.extend(f(n, &text, notes));
                    return;
                }
                Ok(None) => {}
                Err(e) => notes.push(format!("Skipped {e}.")),
            }
        }
    };
    with(&["Cargo.toml"], &mut |_, t, n| cargo::tasks(root, t, os, n));
    with(&["package.json"], &mut |_, t, n| package_json(root, t, os, n));
    // The order in which `make` and `just` look for their file.
    with(&["GNUmakefile", "makefile", "Makefile"], &mut |_, t, _| makefile(root, t, os));
    with(&["justfile", "Justfile", ".justfile"], &mut |_, t, _| justfile(root, t, os));
    with(&["pyproject.toml"], &mut |_, t, n| pyproject(root, t, os, n));
    // Where a framework drives CMake, plain CMake would be the wrong way in.
    if !drives_cmake {
        with(&["CMakeLists.txt"], &mut |_, t, n| cmake::tasks(root, t, os, n));
    }
    with(&["go.mod"], &mut |_, _, _| go(root, os));
    with(&["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"], &mut |_, t, _| {
        gradle(root, t, os)
    });
    with(&["pom.xml"], &mut |_, t, _| maven(root, t, os));
    out.extend(more);
    out
}

/// The package manager the project uses: the one it names, then the one whose
/// lockfile is there. A package in a monorepo has its lockfile further up.
pub fn runner(dir: &Path) -> &'static str {
    for d in dir.ancestors() {
        let named = io::read_text(&d.join("package.json")).ok().flatten().and_then(|t| jsonc::parse_jsonc(&t).ok());
        if let Some(m) = named.as_ref().and_then(|v| v.get("packageManager")).and_then(Value::as_str)
            && let Some(r) = ["pnpm", "yarn", "bun", "npm"].into_iter().find(|r| m.split('@').next() == Some(r))
        {
            return r;
        }
        for (file, r) in [
            ("pnpm-lock.yaml", "pnpm"),
            ("yarn.lock", "yarn"),
            ("bun.lock", "bun"),
            ("bun.lockb", "bun"),
            ("package-lock.json", "npm"),
        ] {
            if d.join(file).is_file() {
                return r;
            }
        }
        if d.join(".git").exists() {
            break;
        }
    }
    "npm"
}

fn package_json(root: &Path, text: &str, os: Os, notes: &mut Vec<String>) -> Vec<Task> {
    let v = match jsonc::parse_jsonc(text) {
        Ok(v) => v,
        Err(e) => {
            notes.push(format!("Skipped package.json: {e}."));
            return Vec::new();
        }
    };
    let Some(scripts) = v.get("scripts").and_then(Value::as_object) else { return Vec::new() };
    let runner = runner(root);
    // `prebuild` runs by itself before `build`.
    let hook =
        |n: &str| ["pre", "post"].iter().any(|p| n.strip_prefix(p).is_some_and(|rest| scripts.contains_key(rest)));
    let own = scripts.iter().filter(|(k, v)| v.is_string() && !k.is_empty() && !hook(k));
    // VS Code says `npm:` whatever the runner is, and `dependsOn` uses that name.
    own.map(|(k, _)| {
        Task::new(
            TaskSource::PackageJson,
            format!("npm: {k}"),
            format!("{runner} run {}", quote(os, k)),
            root,
            guess(k),
        )
    })
    .collect()
}

fn makefile(root: &Path, text: &str, os: Os) -> Vec<Task> {
    let mut out: Vec<Task> = make_targets(text)
        .into_iter()
        .map(|t| {
            let group = if t == "check" { TaskGroup::Test } else { guess(&t) };
            Task::new(TaskSource::Makefile, format!("make: {t}"), format!("make {}", quote(os, &t)), root, group)
        })
        .collect();
    // Plain `make` makes the first target, which is what people build.
    if !out.iter().any(|t| t.group == TaskGroup::Build)
        && let Some(first) = out.first_mut().filter(|t| t.group == TaskGroup::Other)
    {
        first.group = TaskGroup::Build;
    }
    out
}

/// Targets a person would ask for: the `.PHONY` ones, and the others that are
/// not object files, patterns or made from variables.
fn make_targets(text: &str) -> Vec<String> {
    let mut phony: Vec<String> = Vec::new();
    let mut found: Vec<String> = Vec::new();
    let mut define = false;
    let mut lines = text.lines();
    while let Some(first) = lines.next() {
        let mut line = first.to_string();
        while line.ends_with('\\') {
            line.pop();
            line.push(' ');
            let Some(next) = lines.next() else { break };
            line.push_str(next);
        }
        // A line that starts with a tab belongs to a recipe.
        if first.starts_with('\t') {
            continue;
        }
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with("define ") {
            define = true;
        }
        if define {
            define = !line.starts_with("endef");
            continue;
        }
        let Some(colon) = outside(line, |c| c == ':') else { continue };
        let (left, right) = (&line[..colon], &line[colon + 1..]);
        const WORDS: [&str; 7] = ["vpath", "ifeq", "ifneq", "ifdef", "ifndef", "else", "include"];
        if left.split_once(' ').is_some_and(|(first, _)| WORDS.contains(&first)) {
            continue;
        }
        let right = right.trim_start_matches(':');
        // `x := 1`, `x ::= 1`, `x = a:b`, and `x: CFLAGS = -g` are all variables.
        if right.starts_with('=') || left.contains('=') || assigns(right) {
            continue;
        }
        if left.trim() == ".PHONY" {
            phony.extend(right.split_whitespace().map(str::to_string));
            continue;
        }
        let mut left = left.trim();
        while !left.is_empty() {
            let end = outside(left, char::is_whitespace).unwrap_or(left.len());
            found.push(left[..end].to_string());
            left = left[end..].trim_start();
        }
    }
    let phony: HashSet<String> = phony.into_iter().collect();
    let mut seen = HashSet::new();
    found.retain(|t| {
        !t.starts_with('.')
            && !t.contains(['%', '$', '(', ')', '*'])
            && (phony.contains(t) || !t.contains(['.', '/', '\\']))
            && seen.insert(t.clone())
    });
    found
}

/// Where the first such character is that stands outside `$(...)` and `${...}`.
fn outside(line: &str, is: impl Fn(char) -> bool) -> Option<usize> {
    let mut depth = 0usize;
    line.char_indices().find_map(|(i, c)| {
        match c {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        (depth == 0 && is(c)).then_some(i)
    })
}

/// `CFLAGS = -g` or `CFLAGS += -g` after a target's colon.
fn assigns(right: &str) -> bool {
    let Some(i) = right.find('=') else { return false };
    let name = right[..i].trim_end_matches([':', '+', '?', '!']).trim();
    let name = ["export ", "private ", "override "].iter().fold(name, |n, p| n.strip_prefix(p).unwrap_or(n));
    !right[..i].contains(';') && !name.is_empty() && !name.contains(char::is_whitespace)
}

fn justfile(root: &Path, text: &str, os: Os) -> Vec<Task> {
    let mut out: Vec<Task> = Vec::new();
    let mut private = false;
    for line in text.lines() {
        if line.starts_with([' ', '\t', '#']) || line.trim().is_empty() {
            continue;
        }
        if line.starts_with('[') {
            private |= line.contains("private");
            continue;
        }
        let hidden = std::mem::take(&mut private);
        let Some((head, after)) = recipe_head(line) else { continue };
        let mut words = head.split_whitespace();
        let name = words.next().unwrap_or_default().trim_start_matches('@');
        // `x := 1` is a variable, and so is everything with a keyword before it.
        if after.starts_with('=')
            || hidden
            || name.starts_with('_')
            || !is_name(name)
            || matches!(name, "set" | "alias" | "export" | "import" | "mod" | "unexport") && head.contains(' ')
        {
            continue;
        }
        let params = params(head.trim_start_matches('@').strip_prefix(name).unwrap_or_default());
        let needed: Vec<&String> = params.iter().filter(|p| !p.contains('=') && !p.starts_with('*')).collect();
        // Each parameter without a default becomes a question.
        let mut command = format!("just {}", quote(os, name));
        for p in &needed {
            command.push_str(&format!(" \"${{input:{}}}\"", p.trim_start_matches(['+', '$'])));
        }
        let mut task = Task::new(TaskSource::Justfile, format!("just: {name}"), command, root, guess(name));
        task.note_missing(&[]);
        out.push(task);
    }
    out
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// What stands before the `:` of a recipe, where a quoted default may hold one.
fn recipe_head(line: &str) -> Option<(&str, &str)> {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, ':') => return Some((&line[..i], &line[i + 1..])),
            _ => {}
        }
    }
    None
}

/// Parameters, with `name="a b"` kept as one.
fn params(s: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quote = None;
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, c) if c.is_whitespace() => {
                out.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(last) = out.last_mut() {
            last.push(c);
        }
    }
    out.retain(|p| !p.is_empty());
    out
}

fn pyproject(root: &Path, text: &str, os: Os, notes: &mut Vec<String>) -> Vec<Task> {
    let v: Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            notes.push(format!("Skipped pyproject.toml: {}.", cargo::one_line(&e)));
            return Vec::new();
        }
    };
    let at = |path: &[&str]| -> Option<&Table> { path.iter().try_fold(&v, |t, k| t.get(*k)?.as_table()) };
    let names = |path: &[&str]| -> Vec<String> { at(path).map(|t| t.keys().cloned().collect()).unwrap_or_default() };
    // The tool that keeps the environment also runs things inside it.
    let tool = [("uv", "uv.lock"), ("poetry", "poetry.lock"), ("pdm", "pdm.lock")]
        .into_iter()
        .find(|(t, lock)| root.join(lock).is_file() || at(&["tool", t]).is_some())
        .map(|(t, _)| t);
    let python = program(os, &vars::python_in(root, os));
    let mut out: Vec<Task> = Vec::new();
    let mut add = |name: &str, command: String, group, warning: Option<&str>| {
        let name = format!("python: {name}");
        if !out.iter().any(|t| t.name == name) {
            let t = Task::new(TaskSource::Pyproject, name, command, root, group);
            out.push(if let Some(w) = warning { t.warn(w) } else { t });
        }
    };
    for path in [&["project", "scripts"][..], &["tool", "poetry", "scripts"], &["tool", "pdm", "scripts"]] {
        for n in names(path) {
            // pdm keeps shared options under `_`.
            if n == "_" {
                continue;
            }
            let group = if guess(&n) == TaskGroup::Other && path[1] != "pdm" { TaskGroup::Run } else { guess(&n) };
            match tool {
                Some(t) => add(&n, format!("{t} run {}", quote(os, &n)), group, None),
                None => add(
                    &n,
                    quote(os, &n),
                    group,
                    Some("Works once the project is installed, for example with pip install -e ."),
                ),
            }
        }
    }
    let prefix = tool.map(|t| format!("{t} run ")).unwrap_or_default();
    for (path, run) in [(&["tool", "poe", "tasks"][..], "poe"), (&["tool", "taskipy", "tasks"], "task")] {
        for n in names(path) {
            add(&n, format!("{prefix}{run} {}", quote(os, &n)), guess(&n), None);
        }
    }
    for n in names(&["tool", "hatch", "envs", "default", "scripts"]) {
        add(&n, format!("hatch run {}", quote(os, &n)), guess(&n), None);
    }
    if at(&["tool", "pytest"]).is_some() || root.join("tests").is_dir() && text.contains("pytest") {
        let run = if tool.is_some() { format!("{prefix}pytest") } else { format!("{python} -m pytest") };
        add("test", run, TaskGroup::Test, None);
    }
    if let Some(t) = tool.filter(|_| v.contains_key("build-system")) {
        add("build", format!("{t} build"), TaskGroup::Build, None);
    }
    out
}

fn go(root: &Path, os: Os) -> Vec<Task> {
    let task = |name: &str, command: String, group| Task::new(TaskSource::Go, name, command, root, group);
    let mut out = vec![
        task("go: build", "go build ./...".into(), TaskGroup::Build),
        task("go: test", "go test ./...".into(), TaskGroup::Test),
    ];
    let main = |dir: &Path| {
        let mut files =
            io::list(dir).into_iter().filter(|p| io::has_ext(p, "go") && !io::file_name(p).ends_with("_test.go"));
        files.any(|p| {
            io::read_text(&p).ok().flatten().is_some_and(|t| {
                t.lines().any(|l| l.split("//").next().unwrap_or_default().split_whitespace().eq(["package", "main"]))
            })
        })
    };
    if main(root) {
        out.push(task("go: run", "go run .".into(), TaskGroup::Run));
    }
    for d in io::list(&root.join("cmd")).into_iter().filter(|d| d.is_dir() && main(d)) {
        let n = io::file_name(&d);
        out.push(task(&format!("go: run {n}"), format!("go run {}", quote(os, &format!("./cmd/{n}"))), TaskGroup::Run));
    }
    out
}

/// The project's own wrapper if it has one, so the version is the right one.
pub fn wrapper(root: &Path, os: Os, wrapper: &str, plain: &str) -> String {
    let windows = if wrapper == "gradlew" { "gradlew.bat" } else { "mvnw.cmd" };
    match os {
        Os::Windows if root.join(windows).is_file() => format!(".\\{windows}"),
        Os::Windows => plain.to_string(),
        _ if root.join(wrapper).is_file() => format!("./{wrapper}"),
        _ => plain.to_string(),
    }
}

fn gradle(root: &Path, text: &str, os: Os) -> Vec<Task> {
    let g = wrapper(root, os, "gradlew", "gradle");
    let task = |name: &str, group| {
        Task::new(TaskSource::Gradle, format!("gradle: {name}"), format!("{g} {name}"), root, group)
    };
    let mut out = vec![task("build", TaskGroup::Build), task("test", TaskGroup::Test)];
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&["org.springframework.boot"]) {
        out.push(task("bootRun", TaskGroup::Run));
    } else if has(&[
        "id 'application'",
        "id(\"application\")",
        "id \"application\"",
        "apply plugin: 'application'",
        "\n    application\n",
        "mainClass",
    ]) {
        out.push(task("run", TaskGroup::Run));
    }
    out
}

fn maven(root: &Path, text: &str, os: Os) -> Vec<Task> {
    let m = wrapper(root, os, "mvnw", "mvn");
    let task = |name: &str, goal: &str, group| {
        Task::new(TaskSource::Maven, format!("maven: {name}"), format!("{m} {goal}"), root, group)
    };
    let mut out = vec![task("package", "package", TaskGroup::Build), task("test", "test", TaskGroup::Test)];
    if text.contains("spring-boot-maven-plugin") {
        out.push(task("spring-boot:run", "spring-boot:run", TaskGroup::Run));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(t: Vec<Task>) -> Vec<(String, String, TaskGroup)> {
        t.into_iter().map(|t| (t.name, t.command, t.group)).collect()
    }

    #[test]
    fn makefile_targets() {
        let t = "\
CC := gcc
SRC = a.c:b.c
URL ::= x
.PHONY: all clean \\
  docs/html
define HELP
not: a target
endef
all: amp # build it
amp: main.o
\tgcc: -o $@
debug: CFLAGS = -g
debug: export X += 1
debug: all
%.o: %.c
\t$(CC) -c $<
main.o: main.c
$(OUT)/x: y
docs/html: ; echo a=b
clean test:: ; rm -f *.o
ifeq ($(A),b)
.SUFFIXES:
$(info Building for: $(OS))
ifneq (a:b,$(X))
vpath %.c src:lib
export LIST
";
        assert_eq!(make_targets(t), ["all", "amp", "debug", "docs/html", "clean", "test"]);
        assert!(make_targets("a \\").is_empty());
    }

    #[test]
    fn the_first_make_target_is_the_build() {
        let t = makefile(Path::new("/p"), "sim: a.v\ncheck:\n", Os::Linux);
        assert_eq!(
            lines(t),
            [
                ("make: sim".into(), "make sim".into(), TaskGroup::Build),
                ("make: check".into(), "make check".into(), TaskGroup::Test)
            ]
        );
    }

    #[test]
    fn just_recipes() {
        let t = "\
set shell := [\"bash\", \"-c\"]
version := \"1:2\"
export RUST_LOG := 'x'
alias b := build
# a comment: no
build target='a b:c' *flags: lint
  cargo build: {{target}}
@test filter +rest:
  x
_hidden:
[private]
also-hidden:
[group: 'x']
lint:
";
        assert_eq!(
            lines(justfile(Path::new("/p"), t, Os::Linux)),
            [
                ("just: build".into(), "just build".into(), TaskGroup::Build),
                ("just: test".into(), "just test \"${input:filter}\" \"${input:rest}\"".into(), TaskGroup::Test),
                ("just: lint".into(), "just lint".into(), TaskGroup::Other),
            ]
        );
    }
}

//! Opening a folder or a `.code-workspace` file and gathering what is in it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::launch::{self, Launch};
use crate::settings::{self, EditorSettings};
use crate::task::{Task, add_warning};
use crate::user::{UserApp, find_user_setups};
use crate::vars::{self, Ctx, Input};
use crate::{Os, editorconfig, glob::Glob, io, jetbrains, jsonc, manifests, vscode};

/// One folder of the project. Only a `.code-workspace` file has more than one.
#[derive(Debug, Clone)]
pub struct Folder {
    pub name: String,
    pub path: PathBuf,
    settings: Value,
}

/// What `ProjectSetup::load` takes from the machine, so a test can say it.
#[derive(Debug, Clone)]
pub struct LoadOptions {
    pub os: Os,
    pub env: BTreeMap<String, String>,
    pub home: Option<PathBuf>,
    /// The person's own `settings.json`, the weakest layer.
    pub user_settings: Value,
}

impl LoadOptions {
    /// This machine, with no settings of the person's own.
    pub fn current() -> LoadOptions {
        let text = |s: std::ffi::OsString| s.to_string_lossy().into_owned();
        LoadOptions {
            os: Os::current(),
            env: std::env::vars_os().map(|(k, v)| (text(k), text(v))).collect(),
            home: crate::user::home(),
            user_settings: Value::Null,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProjectSetup {
    /// The folder, or the first folder of a workspace file.
    pub root: PathBuf,
    pub folders: Vec<Folder>,
    pub tasks: Vec<Task>,
    pub launches: Vec<Launch>,
    /// Values that tasks ask for as `${input:id}`.
    pub inputs: Vec<Input>,
    /// What was skipped and why, in plain words.
    pub notes: Vec<String>,
    user: Value,
    workspace: Value,
    files_exclude: Vec<String>,
    search_exclude: Vec<String>,
}

impl ProjectSetup {
    /// Loads a folder or a `.code-workspace` file. The weakest layer is the
    /// settings of the VS Code family editor that was used last on this machine.
    pub fn load(root: &Path) -> ProjectSetup {
        let mut o = LoadOptions::current();
        let user = find_user_setups().into_iter().find(|u| u.app != UserApp::JetBrains && u.settings.is_object());
        let note = user.map(|u| {
            let note = format!("Your own settings come from {} ({}).", u.name, u.path.display());
            o.user_settings = u.settings;
            note
        });
        let mut p = ProjectSetup::load_with(root, &o);
        p.notes.splice(0..0, note);
        p
    }

    /// The same with every outside fact given.
    pub fn load_with(root: &Path, o: &LoadOptions) -> ProjectSetup {
        let mut notes = Vec::new();
        let root = std::path::absolute(root).map(|p| io::normalize(&p)).unwrap_or(root.to_path_buf());
        let (file, root) = workspace_file(root, &mut notes);
        let workspace = file.as_ref().map(|f| read_json(f, &io::file_name(f), &mut notes)).unwrap_or(Value::Null);
        let (root, mut folders) = match &file {
            // A workspace file that was opened itself says which folders count.
            Some(f) if root == *f => workspace_folders(f, &workspace, &mut notes),
            _ => (root.clone(), vec![(io::file_name(&root), root)]),
        };
        if folders.is_empty() {
            folders.push((io::file_name(&root), root.clone()));
        }
        if !root.is_dir() {
            notes.push(format!("{} is not a folder.", root.display()));
        }

        let ws_settings = workspace.get("settings").cloned().unwrap_or(Value::Null);
        let many = folders.len() > 1;
        let mut p = ProjectSetup {
            root: root.clone(),
            folders: Vec::new(),
            tasks: Vec::new(),
            launches: Vec::new(),
            inputs: Vec::new(),
            notes: Vec::new(),
            user: o.user_settings.clone(),
            workspace: ws_settings,
            files_exclude: Vec::new(),
            search_exclude: Vec::new(),
        };
        for (i, (name, path)) in folders.iter().enumerate() {
            let dir = path.join(".vscode");
            let label = |f: &str| if many { format!("{name}/.vscode/{f}") } else { format!(".vscode/{f}") };
            let own = read_json(&dir.join("settings.json"), &label("settings.json"), &mut notes);
            let layers = vec![&o.user_settings, &p.workspace, &own];
            let ctx = Ctx { os: o.os, root: path, folders: &folders, env: &o.env, home: o.home.as_deref(), layers };
            let before = p.tasks.len();
            let mut add = |tasks: &Value, launch: &Value, from: [&str; 2], notes: &mut Vec<String>| {
                p.tasks.extend(vscode::read(tasks, &ctx, from[0], notes));
                p.launches.extend(launch::read(launch, &ctx, from[1], notes));
                p.inputs.extend(vars::inputs(tasks).into_iter().chain(vars::inputs(launch)));
            };
            if i == 0
                && let Some(f) = &file
            {
                let part = |k: &str| workspace.get(k).unwrap_or(&Value::Null);
                let name = io::file_name(f);
                add(part("tasks"), part("launch"), [&name, &name], &mut notes);
            }
            let (tasks, launch) = (label("tasks.json"), label("launch.json"));
            let tasks_json = read_json(&dir.join("tasks.json"), &tasks, &mut notes);
            let launch_json = read_json(&dir.join("launch.json"), &launch, &mut notes);
            add(&tasks_json, &launch_json, [&tasks, &launch], &mut notes);

            let (t, l) = jetbrains::read(&ctx, &mut notes);
            p.tasks.extend(t);
            p.launches.extend(l);
            p.tasks.extend(manifests::tasks(path, o.os, &mut notes));
            if many && i > 0 {
                // Two folders can both have `npm: build`. The first keeps the name.
                let (first, rest) = p.tasks.split_at_mut(before);
                let names: std::collections::HashSet<String> = first.iter().map(|t| t.name.clone()).collect();
                for t in rest.iter_mut().filter(|t| names.contains(&t.name)) {
                    t.name = format!("{} ({name})", t.name);
                }
            }
            p.folders.push(Folder { name: name.clone(), path: path.clone(), settings: own });
        }
        let mut seen = std::collections::HashSet::new();
        p.inputs.retain(|i| seen.insert(i.id.clone()));

        let mut layers = vec![&p.user, &p.workspace];
        layers.extend(p.folders.iter().map(|f| &f.settings));
        let files = settings::excludes(&layers, "files.exclude", &mut notes);
        let search = settings::excludes(&layers, "search.exclude", &mut notes);
        (p.files_exclude, p.search_exclude) = (files, search);
        check_dependencies(&mut p.tasks);
        p.notes = notes;
        p
    }

    /// The settings for one file: the person's own, then the workspace file,
    /// then `.vscode/settings.json`, then `.editorconfig`, which wins. Reads
    /// `.editorconfig` from disk each time, so an edit to one holds at once.
    pub fn editor(&self, file: &Path, language_id: &str) -> EditorSettings {
        self.editor_with_notes(file, language_id).0
    }

    /// The same, with what is wrong in the `.editorconfig` files on the way.
    pub fn editor_with_notes(&self, file: &Path, language_id: &str) -> (EditorSettings, Vec<String>) {
        let file = io::normalize(&self.root.join(file));
        let mut layers = vec![&self.user, &self.workspace];
        let folder =
            self.folders.iter().filter(|f| file.starts_with(&f.path)).max_by_key(|f| f.path.components().count());
        layers.extend(folder.or(self.folders.first()).map(|f| &f.settings));
        let mut s = settings::from_vscode(&layers, language_id);
        let (props, notes) = editorconfig::properties(&file);
        settings::apply_editorconfig(&mut s, &props);
        (s, notes)
    }

    /// Patterns from `files.exclude` and `search.exclude`, for a file search.
    pub fn excluded(&self) -> Vec<String> {
        let more = self.search_exclude.iter().filter(|g| !self.files_exclude.contains(g));
        self.files_exclude.iter().chain(more).cloned().collect()
    }

    /// Only `files.exclude`: what the file tree hides too.
    pub fn files_excluded(&self) -> &[String] {
        &self.files_exclude
    }

    /// `excluded` ready to match with. Keep the result for a whole search.
    pub fn exclude_globs(&self) -> Vec<Glob> {
        self.excluded().iter().filter_map(|g| Glob::new(g).ok()).collect()
    }

    pub fn task(&self, name: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.name == name)
    }

    /// The task and everything it depends on, in the order to run them. Each
    /// runs once. An error says which name is missing or goes in a circle.
    pub fn plan(&self, name: &str) -> Result<Vec<&Task>, String> {
        let first =
            self.tasks.iter().position(|t| t.name == name).ok_or(format!("There is no task named \"{name}\"."))?;
        let by_name = index(&self.tasks);
        #[derive(Clone, Copy, PartialEq)]
        enum Mark {
            New,
            Open,
            Done,
        }
        let mut marks = vec![Mark::New; self.tasks.len()];
        let mut out = Vec::new();
        // A list in place of recursion: a long chain must not end the stack.
        let mut stack = vec![(first, 0)];
        marks[first] = Mark::Open;
        while let Some((t, next)) = stack.pop() {
            let task = &self.tasks[t];
            let Some(dep) = task.depends_on.get(next) else {
                marks[t] = Mark::Done;
                out.push(task);
                continue;
            };
            stack.push((t, next + 1));
            let d = *by_name
                .get(dep.as_str())
                .ok_or(format!("\"{}\" depends on \"{dep}\", which does not exist.", task.name))?;
            match marks[d] {
                Mark::Done => {}
                Mark::Open => return Err(format!("\"{}\" and \"{dep}\" wait for each other.", task.name)),
                Mark::New => {
                    marks[d] = Mark::Open;
                    stack.push((d, 0));
                }
            }
        }
        Ok(out)
    }
}

fn index(tasks: &[Task]) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for (i, t) in tasks.iter().enumerate() {
        out.entry(t.name.as_str()).or_insert(i);
    }
    out
}

fn check_dependencies(tasks: &mut [Task]) {
    let names: std::collections::HashSet<String> = tasks.iter().map(|t| t.name.clone()).collect();
    for t in tasks {
        for d in t.depends_on.iter().filter(|d| !names.contains(*d)) {
            add_warning(&mut t.warning, format!("Depends on \"{d}\", which does not exist."));
        }
    }
}

fn read_json(path: &Path, label: &str, notes: &mut Vec<String>) -> Value {
    let text = match io::read_text(path) {
        Ok(Some(t)) => t,
        Ok(None) => return Value::Null,
        Err(e) => {
            notes.push(format!("Skipped {e}."));
            return Value::Null;
        }
    };
    jsonc::parse_jsonc(&text).unwrap_or_else(|e| {
        notes.push(format!("Skipped {label}: {e}."));
        Value::Null
    })
}

/// The workspace file to use, and what was opened.
fn workspace_file(root: PathBuf, notes: &mut Vec<String>) -> (Option<PathBuf>, PathBuf) {
    if root.is_file() {
        if io::has_ext(&root, "code-workspace") {
            return (Some(root.clone()), root);
        }
        notes.push(format!("{} is a file, so its folder was opened.", io::file_name(&root)));
        let dir = root.parent().unwrap_or(&root).to_path_buf();
        return (None, dir);
    }
    let found: Vec<PathBuf> = io::list(&root).into_iter().filter(|p| io::has_ext(p, "code-workspace")).collect();
    // With settings of its own the folder needs no guess.
    if root.join(".vscode/settings.json").is_file() {
        return (None, root);
    }
    match found.as_slice() {
        [one] => {
            notes.push(format!(
                "Settings and tasks come from {}. Open that file to get all of its folders.",
                io::file_name(one)
            ));
            (Some(one.clone()), root)
        }
        [] => (None, root),
        more => {
            notes.push(format!(
                "There are {} .code-workspace files here. Open one of them to use its settings.",
                more.len()
            ));
            (None, root)
        }
    }
}

fn workspace_folders(file: &Path, v: &Value, notes: &mut Vec<String>) -> (PathBuf, Vec<(String, PathBuf)>) {
    let dir = file.parent().unwrap_or(file).to_path_buf();
    let mut out = Vec::new();
    for f in v.get("folders").and_then(Value::as_array).into_iter().flatten() {
        let Some(path) = f.get("path").and_then(Value::as_str) else {
            let uri = f.get("uri").and_then(Value::as_str).unwrap_or("without a path");
            notes.push(format!("Skipped a folder that is not on this machine: {uri}."));
            continue;
        };
        let path = io::join(&dir, path);
        if !path.is_dir() {
            notes.push(format!("The folder {} is in the workspace but not on the disk.", path.display()));
            continue;
        }
        let name = f.get("name").and_then(Value::as_str).map_or(io::file_name(&path), str::to_string);
        out.push((name, path));
    }
    let root = out.first().map_or(dir, |(_, p): &(String, PathBuf)| p.clone());
    (root, out)
}

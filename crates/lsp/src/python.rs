//! What a Python server is told of the project: its own environment, and how strict to be.
//!
//! An environment of the server's own system is given as the interpreter, and the server asks it for its folders. One of the
//! other system (a Windows `.venv`, and the server in WSL) cannot run there, so its package folders are given instead.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::paths::PathMap;

/// The names that people and tools give the environment in a project, the usual one first.
const NAMES: [&str; 3] = [".venv", "venv", "env"];

struct Env {
    folder: PathBuf,
    /// Made on Windows: `Scripts` and `Lib` in place of `bin` and `lib/python3.x`.
    windows: bool,
}

fn env_of(root: &Path) -> Option<Env> {
    NAMES.iter().map(|name| root.join(name)).filter(|folder| folder.join("pyvenv.cfg").is_file()).find_map(|folder| {
        let windows = folder.join("Scripts").is_dir();
        (windows || folder.join("bin").is_dir()).then_some(Env { folder, windows })
    })
}

/// Where the packages are, and the folders that `.pth` files name (an editable install).
fn packages(env: &Env) -> Vec<PathBuf> {
    let sites = if env.windows {
        vec![env.folder.join("Lib").join("site-packages")]
    } else {
        let mut all: Vec<_> = list(&env.folder.join("lib")).into_iter().map(|p| p.join("site-packages")).collect();
        all.sort();
        all
    };
    let mut found = vec![];
    for site in sites.into_iter().filter(|s| s.is_dir()) {
        let mut paths: Vec<_> = list(&site).into_iter().filter(|p| p.extension().is_some_and(|e| e == "pth")).collect();
        paths.sort();
        found.push(site.clone());
        for text in paths.iter().filter_map(|p| std::fs::read_to_string(p).ok()) {
            // Python runs a line that starts with `import`. We only read.
            let named = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("import ") && !l.starts_with("import\t"));
            for folder in named.map(|l| site.join(l)).filter(|f| f.is_dir()) {
                if !found.contains(&folder) {
                    found.push(folder);
                }
            }
        }
    }
    found
}

fn list(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|item| item.path()).collect()
}

/// The settings as one tree. Null for a server that is not one of Python. basedpyright 1.40 asks for `python` and for
/// `basedpyright` as a whole, with `analysis` inside; others ask for `python.analysis`. [`section`] answers both.
///
/// "standard" is what is used when the project says nothing. The servers put a `pyrightconfig.json` or a `pyproject.toml`
/// over it. basedpyright alone would take its strictest checks, and a beginner's one mistake is lost among them.
pub(crate) fn settings(server: &str, root: &Path, map: &PathMap) -> Value {
    if !matches!(server, "basedpyright" | "pyright") {
        return Value::Null;
    }
    let mut python = json!({});
    let mut analysis = json!({ "typeCheckingMode": "standard" });
    if let Some(env) = env_of(root) {
        let server_on_windows = cfg!(windows) && !matches!(map, PathMap::Wsl { .. });
        if env.windows == server_on_windows {
            let program = if env.windows { env.folder.join("Scripts").join("python.exe") } else { env.folder.join("bin").join("python") };
            python["pythonPath"] = json!(map.to_server(&program));
        } else {
            analysis["extraPaths"] = packages(&env).iter().map(|p| map.to_server(p)).collect();
        }
    }
    python["analysis"] = analysis.clone();
    json!({ "python": python, "basedpyright": { "analysis": analysis } })
}

/// The answer to a question for the section `name`, such as `python.analysis`: what is usual, with the caller's `own`
/// settings (`{"basedpyright.analysis": {...}}` or the same as a tree) laid over it.
pub(crate) fn section(usual: &Value, own: &Value, name: &str) -> Value {
    let mut tree = usual.clone();
    for (path, value) in own.as_object().into_iter().flatten() {
        lay(&mut tree, &path.rsplit('.').fold(value.clone(), |inside, part| json!({ (part): inside })));
    }
    name.split('.').fold(&tree, |at, part| &at[part]).clone()
}

fn lay(under: &mut Value, over: &Value) {
    match (under, over) {
        (Value::Object(under), Value::Object(over)) => over.iter().for_each(|(k, v)| lay(under.entry(k.clone()).or_insert(Value::Null), v)),
        (under, over) => *under = over.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(tag: &str, folders: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("quarter-lsp-py-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        folders.iter().for_each(|f| std::fs::create_dir_all(root.join(f)).unwrap());
        root
    }

    #[test]
    fn an_environment_of_the_same_system_is_the_interpreter_and_the_other_gives_its_folders() {
        let root = project("two", &[".venv/Scripts", ".venv/Lib/site-packages", "venv/bin", "venv/lib/python3.12/site-packages"]);
        // Without pyvenv.cfg a folder of that name is not an environment.
        assert_eq!(settings("pyright", &root, &PathMap::Native)["python"], json!({ "analysis": { "typeCheckingMode": "standard" } }));
        std::fs::write(root.join("venv/pyvenv.cfg"), "").unwrap();
        let (unix, windows) = (root.join("venv"), root.join(".venv"));
        let same = |e: &Path, s: &Value| s["python"]["pythonPath"].as_str().is_some_and(|p| Path::new(p).starts_with(e)) && s["python"]["analysis"]["extraPaths"].is_null();
        let other = |e: &Path, s: &Value| s["python"]["pythonPath"].is_null() && s["python"]["analysis"]["extraPaths"][0].as_str().is_some_and(|p| Path::new(p).starts_with(e) && p.ends_with("site-packages"));
        let s = settings("basedpyright", &root, &PathMap::Native);
        assert!(if cfg!(windows) { other(&unix, &s) } else { same(&unix, &s) }, "{s}");
        // `.venv` comes first once it is one.
        std::fs::write(windows.join("pyvenv.cfg"), "").unwrap();
        let s = settings("basedpyright", &root, &PathMap::Native);
        assert!(if cfg!(windows) { same(&windows, &s) } else { other(&windows, &s) }, "{s}");
        assert_eq!(s["python"]["analysis"], s["basedpyright"]["analysis"]);
        // The server in WSL, the project on a Windows disk: the folders, as Linux writes them.
        #[cfg(windows)]
        {
            let s = settings("basedpyright", &root, &PathMap::Wsl { share: r"\\wsl.localhost\Ubuntu".into() });
            assert!(s["python"]["analysis"]["extraPaths"][0].as_str().is_some_and(|p| p.starts_with("/mnt/") && p.ends_with("/.venv/Lib/site-packages")), "{s}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_path_file_adds_its_folders_and_its_code_is_not_run() {
        let root = project("pth", &[".venv/Scripts", ".venv/Lib/site-packages", "src"]);
        let site = root.join(".venv/Lib/site-packages");
        std::fs::write(root.join(".venv/pyvenv.cfg"), "").unwrap();
        std::fs::write(site.join("a.pth"), "# words\nimport sys; sys.exit()\n../../../src\nno-such-folder\n").unwrap();
        let env = env_of(&root).unwrap();
        assert_eq!(packages(&env), [root.join(".venv").join("Lib").join("site-packages"), site.join("../../../src")]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_servers_of_python_are_told() {
        assert!(settings("clangd", Path::new("/"), &PathMap::Native).is_null());
        assert_eq!(settings("pyright", Path::new("/no/such"), &PathMap::Native)["python"]["analysis"]["typeCheckingMode"], "standard");
    }

    #[test]
    fn a_question_is_answered_for_the_whole_and_for_a_part_and_the_callers_word_comes_first() {
        let usual = json!({ "python": { "pythonPath": "p", "analysis": { "typeCheckingMode": "standard", "extraPaths": ["x"] } } });
        let own = json!({ "python.analysis": { "typeCheckingMode": "strict" }, "gopls": { "a": 1 } });
        let analysis = json!({ "typeCheckingMode": "strict", "extraPaths": ["x"] });
        assert_eq!(section(&usual, &own, "python"), json!({ "pythonPath": "p", "analysis": analysis }));
        assert_eq!(section(&usual, &own, "python.analysis"), analysis);
        assert_eq!(section(&Value::Null, &own, "gopls"), json!({ "a": 1 }));
        assert_eq!(section(&Value::Null, &Value::Null, "clangd"), Value::Null);
    }
}

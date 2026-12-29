//! A person's own setup in the editors on this machine.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use quarter_formats_next::sqlite;
use roxmltree::Node;
use serde_json::Value;

use crate::keymap::{self, Preset};
use crate::settings::{self, fonts};
use crate::{Os, io, jetbrains, jsonc};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UserApp {
    VsCode,
    VsCodeInsiders,
    VsCodium,
    Cursor,
    Windsurf,
    JetBrains,
}

/// The VS Code family: settings folder, name, extensions folder in the home.
const FAMILY: [(UserApp, &str, &str, &str); 5] = [
    (UserApp::VsCode, "Code", "VS Code", ".vscode"),
    (UserApp::VsCodeInsiders, "Code - Insiders", "VS Code Insiders", ".vscode-insiders"),
    (UserApp::VsCodium, "VSCodium", "VSCodium", ".vscode-oss"),
    (UserApp::Cursor, "Cursor", "Cursor", ".cursor"),
    (UserApp::Windsurf, "Windsurf", "Windsurf", ".windsurf"),
];

/// `state.vscdb` holds the state of every extension and can grow large.
const MAX_STATE: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct UserSetup {
    pub app: UserApp,
    /// `VS Code`, `Cursor`, `PyCharm 2026.3`.
    pub name: String,
    /// The `User` folder, or the settings folder of a JetBrains IDE.
    pub path: PathBuf,
    /// `settings.json` as it is. `Null` for a JetBrains IDE or a broken file.
    pub settings: Value,
    /// The text of `keybindings.json`, for `keymap::import_vscode`.
    pub keybindings: Option<String>,
    /// The name of the JetBrains keymap, when it is not the default one.
    pub keymap: Option<String>,
    /// The theme's name. For a JetBrains IDE, its editor colour scheme.
    pub theme: Option<String>,
    pub font_family: Option<String>,
    pub font_size: Option<f32>,
    /// Folders and workspace files, the last used first.
    pub recent: Vec<PathBuf>,
    /// When the editor last saved its state.
    pub last_used: Option<SystemTime>,
    /// What could not be read and why.
    pub notes: Vec<String>,
}

pub fn home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// Every editor setup on this machine, the last used first. Of a JetBrains IDE
/// that is there in several versions, only the newest counts.
pub fn find_user_setups() -> Vec<UserSetup> {
    let Some(home) = home() else { return Vec::new() };
    let os = Os::current();
    let set = match os {
        Os::Windows => std::env::var_os("APPDATA"),
        Os::Linux => std::env::var_os("XDG_CONFIG_HOME"),
        Os::Mac => None,
    };
    let config = set.map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| match os {
        Os::Windows => home.join("AppData/Roaming"),
        Os::Mac => home.join("Library/Application Support"),
        Os::Linux => home.join(".config"),
    });
    find_in(&home, &config)
}

/// The same for a given home and settings folder.
pub(crate) fn find_in(home: &Path, config: &Path) -> Vec<UserSetup> {
    let mut dirs: Vec<PathBuf> = FAMILY.iter().map(|f| config.join(f.1).join("User")).collect();
    for (id, dir) in [("com.visualstudio.code", "Code"), ("com.vscodium.codium", "VSCodium")] {
        dirs.push(home.join(".var/app").join(id).join("config").join(dir).join("User"));
    }
    dirs.retain(|d| d.is_dir());
    let mut newest: Vec<(String, Vec<u32>, PathBuf)> = Vec::new();
    for vendor in ["JetBrains", "Google"] {
        for d in io::list(&config.join(vendor)).into_iter().filter(|d| d.join("options").is_dir()) {
            let (product, version) = product(&io::file_name(&d));
            match newest.iter_mut().find(|n| n.0 == product) {
                Some(n) if n.1 >= version => {}
                Some(n) => *n = (product, version, d),
                None => newest.push((product, version, d)),
            }
        }
    }
    dirs.extend(newest.into_iter().map(|n| n.2));
    let mut out: Vec<UserSetup> = dirs.iter().filter_map(|d| load_with(d, home).ok()).collect();
    out.sort_by_key(|u| std::cmp::Reverse(u.last_used));
    out
}

/// `PyCharm2026.3` is `PyCharm` and `[2026, 3]`.
fn product(dir: &str) -> (String, Vec<u32>) {
    let at = dir.find(|c: char| c.is_ascii_digit()).unwrap_or(dir.len());
    (dir[..at].to_string(), dir[at..].split('.').filter_map(|n| n.parse().ok()).collect())
}

impl UserSetup {
    /// Loads one setup: the `User` folder of a VS Code family editor, or the
    /// settings folder of a JetBrains IDE. A broken file inside it is a note.
    pub fn load(path: &Path) -> Result<UserSetup, String> {
        load_with(path, &home().unwrap_or_default())
    }

    /// The Kernel keys closest to what the hands know.
    pub fn preset(&self) -> Preset {
        match (&self.app, &self.keymap) {
            (UserApp::JetBrains, Some(k))
                if k.to_lowercase().starts_with("vscode") || k.starts_with("Visual Studio Code") =>
            {
                Preset::VsCode
            }
            (UserApp::JetBrains, _) => Preset::JetBrains,
            _ => Preset::VsCode,
        }
    }

    /// The person's own keys, if there are any.
    pub fn own_keys(&self) -> Option<Result<keymap::Import, String>> {
        self.keybindings.as_deref().map(keymap::import_vscode)
    }

    /// The file of a theme by its name, from the editor's extensions and from
    /// the editor itself. For `theme::load`.
    pub fn theme_file(&self, name: &str) -> Option<PathBuf> {
        let home = home()?;
        let mut dirs: Vec<PathBuf> =
            FAMILY.iter().filter(|f| f.0 == self.app).map(|f| home.join(f.3).join("extensions")).collect();
        dirs.extend(builtin_extensions(self.app, &home));
        theme_in(&dirs, name)
    }
}

/// Where the editor's own extensions live in a usual install.
fn builtin_extensions(app: UserApp, home: &Path) -> Vec<PathBuf> {
    let (mac, windows, linux) = match app {
        UserApp::VsCode => ("Visual Studio Code", "Microsoft VS Code", "code"),
        UserApp::VsCodeInsiders => ("Visual Studio Code - Insiders", "Microsoft VS Code Insiders", "code-insiders"),
        UserApp::VsCodium => ("VSCodium", "VSCodium", "codium"),
        UserApp::Cursor => ("Cursor", "cursor", "cursor"),
        UserApp::Windsurf => ("Windsurf", "Windsurf", "windsurf"),
        UserApp::JetBrains => return Vec::new(),
    };
    let tail = "resources/app/extensions";
    match Os::current() {
        Os::Mac => [Path::new("/Applications"), &home.join("Applications")]
            .iter()
            .map(|a| a.join(format!("{mac}.app/Contents/Resources/app/extensions")))
            .collect(),
        Os::Windows => {
            let local = home.join("AppData/Local/Programs").join(windows);
            // Newer versions keep the app one folder deeper, named by its commit.
            let deeper: Vec<PathBuf> =
                io::list(&local).into_iter().map(|d| d.join(tail)).filter(|d| d.is_dir()).collect();
            [local.join(tail), Path::new("C:/Program Files").join(windows).join(tail)]
                .into_iter()
                .chain(deeper)
                .collect()
        }
        Os::Linux => ["/usr/share", "/opt", "/usr/lib"].iter().map(|d| Path::new(d).join(linux).join(tail)).collect(),
    }
}

/// A theme goes by its `id`, or by its `label` when it has no id.
pub(crate) fn theme_in(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    for ext in dirs.iter().flat_map(|d| io::list(d)) {
        let read = |f: &str| io::read_text(&ext.join(f)).ok().flatten().and_then(|t| jsonc::parse_jsonc(&t).ok());
        let Some(package) = read("package.json") else { continue };
        let Some(themes) = package.get("contributes").and_then(|c| c.get("themes")).and_then(Value::as_array) else {
            continue;
        };
        let mut words = None;
        for t in themes {
            let text = |k: &str| t.get(k).and_then(Value::as_str);
            let label = text("label").unwrap_or_default();
            // `%key%` stands for a text in the extension's table of words.
            let label = match label.strip_prefix('%').and_then(|l| l.strip_suffix('%')) {
                Some(key) => {
                    let words = words.get_or_insert_with(|| read("package.nls.json").unwrap_or(Value::Null));
                    words
                        .get(key)
                        .and_then(|w| w.as_str().or_else(|| w.get("message")?.as_str()))
                        .unwrap_or(label)
                        .to_string()
                }
                None => label.to_string(),
            };
            if (text("id") == Some(name) || label == name)
                && let Some(p) = text("path")
            {
                return Some(io::join(&ext, p)).filter(|p| p.is_file());
            }
        }
    }
    None
}

pub(crate) fn load_with(path: &Path, home: &Path) -> Result<UserSetup, String> {
    if !path.is_dir() {
        return Err(format!("{} is not a folder", path.display()));
    }
    let mut u = UserSetup {
        app: UserApp::JetBrains,
        name: String::new(),
        path: path.to_path_buf(),
        settings: Value::Null,
        keybindings: None,
        keymap: None,
        theme: None,
        font_family: None,
        font_size: None,
        recent: Vec::new(),
        last_used: None,
        notes: Vec::new(),
    };
    if path.join("options").is_dir() {
        load_jetbrains(&mut u, home);
        return Ok(u);
    }
    let parent = path.parent().map(io::file_name).unwrap_or_default();
    let known = FAMILY.iter().find(|f| f.1 == parent);
    if known.is_none() && !path.join("settings.json").is_file() && !path.join("globalStorage").is_dir() {
        return Err(format!("{} holds no settings of VS Code or a JetBrains IDE", path.display()));
    }
    (u.app, u.name) = known.map_or((UserApp::VsCode, parent.clone()), |f| (f.0, f.2.to_string()));
    load_vscode(&mut u, home);
    Ok(u)
}

fn load_vscode(u: &mut UserSetup, home: &Path) {
    let text = |u: &mut UserSetup, f: &str| {
        io::read_text(&u.path.join(f)).unwrap_or_else(|e| {
            u.notes.push(format!("Skipped {e}."));
            None
        })
    };
    if let Some(t) = text(u, "settings.json") {
        match jsonc::parse_jsonc(&t) {
            Ok(v) => u.settings = v,
            Err(e) => u.notes.push(format!("Skipped settings.json: {e}.")),
        }
    }
    u.keybindings = text(u, "keybindings.json");
    u.theme = settings::get_str(&u.settings, "workbench.colorTheme");
    let s = settings::from_vscode(&[&u.settings], "");
    (u.font_family, u.font_size) = (s.font_family, s.font_size);

    let storage = u.path.join("globalStorage/storage.json");
    let state = u.path.join("globalStorage/state.vscdb");
    u.last_used = [&storage, &state].iter().filter_map(|p| p.metadata().ok()?.modified().ok()).max();
    // Since 2026 VS Code keeps the list in a file that its editions share.
    let shared =
        FAMILY.iter().find(|f| f.0 == u.app).map(|f| home.join(format!("{}-shared/sharedStorage/state.vscdb", f.3)));
    for db in shared.iter().chain([&state]) {
        match recent_in_db(db) {
            Ok(Some(v)) => add_recent(&mut u.recent, &v),
            Ok(None) => {}
            Err(e) => u.notes.push(format!("The recent folders in {} could not be read: {e}.", db.display())),
        }
    }
    if let Ok(Some(t)) = io::read_text(&storage)
        && let Ok(v) = jsonc::parse_jsonc(&t)
    {
        if let Some(list) = v.get("openedPathsList") {
            add_recent(&mut u.recent, list);
        }
        menu_recent(&v, &mut u.recent);
    }
}

fn recent_in_db(path: &Path) -> Result<Option<Value>, String> {
    let Some(bytes) = io::read_bytes(path, MAX_STATE)? else { return Ok(None) };
    let err = |e: quarter_formats_next::ReadError| e.to_string();
    let db = sqlite::Db::open(&bytes).map_err(err)?;
    let schema = db.schema().map_err(err)?;
    let table = schema.iter().find(|s| s.kind == "table" && s.name == "ItemTable").ok_or("it has no ItemTable")?;
    for row in db.rows(table.root, usize::MAX).map_err(err)? {
        if let [sqlite::Value::Text(k), sqlite::Value::Text(v), ..] = row.as_slice()
            && k == "history.recentlyOpenedPathsList"
        {
            return jsonc::parse_jsonc(v).map(Some);
        }
    }
    Ok(None)
}

/// The list in its new form (`entries`) and its old ones.
fn add_recent(to: &mut Vec<PathBuf>, v: &Value) {
    let items = |k: &str| v.get(k).and_then(Value::as_array).into_iter().flatten();
    for e in items("entries").chain(items("workspaces3")).chain(items("workspaces2")).chain(items("folders2")) {
        let workspace = e.get("workspace").and_then(|w| w.get("configPath")).or(e.get("configURIPath"));
        let uri = e.get("folderUri").or(workspace).unwrap_or(e).as_str();
        push(to, uri.and_then(file_uri));
    }
}

/// The File menu that the editor saved, which names the last few folders.
fn menu_recent(v: &Value, to: &mut Vec<PathBuf>) {
    let file = v.pointer("/lastKnownMenubarData/menus/File/items").and_then(Value::as_array).into_iter().flatten();
    for i in file.filter_map(|m| m.pointer("/submenu/items")?.as_array()).flatten() {
        if matches!(i.get("id").and_then(Value::as_str), Some("openRecentFolder" | "openRecentWorkspace"))
            && i.pointer("/uri/scheme").and_then(Value::as_str) == Some("file")
        {
            let path = i.pointer("/uri/path").and_then(Value::as_str);
            push(to, path.map(|p| PathBuf::from(drive(p))));
        }
    }
}

fn push(to: &mut Vec<PathBuf>, p: Option<PathBuf>) {
    if let Some(p) = p.filter(|p| !p.as_os_str().is_empty() && !to.contains(p)) {
        to.push(p);
    }
}

/// The path of a `file:` address. Folders on other machines have none.
pub(crate) fn file_uri(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut bytes = Vec::new();
    let mut b = rest.bytes();
    while let Some(c) = b.next() {
        if c == b'%' {
            let hex = [b.next()?, b.next()?];
            bytes.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            bytes.push(c);
        }
    }
    let path = String::from_utf8(bytes).ok()?;
    // `file://server/share` is a Windows network path.
    Some(PathBuf::from(if path.starts_with('/') { drive(&path) } else { format!("//{path}") }))
}

/// `/c:/Users` is `c:/Users`.
fn drive(p: &str) -> String {
    let b = p.as_bytes();
    if b.len() > 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        p[1..].to_string()
    } else {
        p.to_string()
    }
}

fn load_jetbrains(u: &mut UserSetup, home: &Path) {
    let (name, _) = product(&io::file_name(&u.path));
    u.name = format!("{name} {}", &io::file_name(&u.path)[name.len()..]).trim().to_string();
    let mut notes = Vec::new();
    let mut with = |f: &str, read: &mut dyn FnMut(Node)| {
        let path = u.path.join("options").join(f);
        match io::read_text(&path) {
            Ok(Some(t)) => match jetbrains::parse(&t) {
                Ok(d) => read(d.root_element()),
                Err(e) => notes.push(format!("Skipped {f}: {e}.")),
            },
            Ok(None) => {}
            Err(e) => notes.push(format!("Skipped {e}.")),
        }
    };
    let (mut theme, mut family, mut size, mut keymap) = (None, None, None, None);
    let mut recent: Vec<(u64, String)> = Vec::new();
    with("colors.scheme.xml", &mut |n| {
        let name = n.descendants().find(|n| n.has_tag_name("global_color_scheme")).and_then(|n| n.attribute("name"));
        // An edited copy of a scheme carries this mark.
        theme = name.map(|n| n.trim_start_matches("_@user_").to_string());
    });
    with("editor-font.xml", &mut |n| {
        let font = n.descendants().find(|n| n.attribute("name") == Some("DefaultFont"));
        family = font.and_then(|f| jetbrains::value(f, "FONT_FAMILY")).and_then(|f| fonts(f).into_iter().next());
        // The newer option holds sizes such as 13.5.
        size = font
            .and_then(|f| jetbrains::value(f, "FONT_SIZE_2D").or(jetbrains::value(f, "FONT_SIZE")))
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|s| (1.0..=1000.0).contains(s));
    });
    for f in ["keymap.xml", "mac/keymap.xml", "windows/keymap.xml", "linux/keymap.xml"] {
        with(f, &mut |n| {
            let name = n.descendants().find(|n| n.has_tag_name("active_keymap")).and_then(|n| n.attribute("name"));
            keymap = keymap.take().or(name.map(str::to_string));
        });
    }
    // Rider keeps solutions in a file of its own.
    for f in ["recentProjects.xml", "recentSolutions.xml"] {
        with(f, &mut |n| {
            for e in n.descendants().filter(|n| n.has_tag_name("entry")) {
                let Some(key) = e.attribute("key") else { continue };
                let when = ["activationTimestamp", "projectOpenTimestamp"];
                let time = e.descendants().filter(|o| o.attribute("name").is_some_and(|n| when.contains(&n)));
                recent.push((
                    time.filter_map(|o| o.attribute("value")?.parse().ok()).max().unwrap_or(0),
                    key.to_string(),
                ));
            }
            if let Some(c) = n.descendants().find(|n| n.has_tag_name("component")) {
                recent.extend(jetbrains::list(c, "recentPaths").into_iter().map(|p| (0, p)));
            }
        });
    }
    (u.theme, u.font_family, u.font_size, u.keymap) = (theme, family, size, keymap);
    recent.sort_by_key(|r| std::cmp::Reverse(r.0));
    u.last_used = recent
        .first()
        .filter(|r| r.0 > 0)
        .and_then(|r| SystemTime::UNIX_EPOCH.checked_add(std::time::Duration::from_millis(r.0)));
    let home = home.to_string_lossy();
    for (_, p) in recent {
        let p = p.replace("$USER_HOME$", &home);
        // Any macro that is left names a place inside the IDE.
        push(&mut u.recent, (!p.contains('$')).then(|| PathBuf::from(p)));
    }
    u.notes = notes;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_addresses() {
        let p = |s: &str| file_uri(s).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(p("file:///home/a%20b/%C3%A9").as_deref(), Some("/home/a b/é"));
        assert_eq!(p("file:///c%3A/Users/x").as_deref(), Some("c:/Users/x"));
        assert_eq!(p("file://server/share").as_deref(), Some("//server/share"));
        for bad in ["vscode-remote://ssh-remote+pc/home", "file:///a%2", "file:///%zz", "file:///%ff", ""] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert_eq!(product("IntelliJIdea2026.1"), ("IntelliJIdea".into(), vec![2026, 1]));
        assert!(product("PyCharm2025.10").1 > product("PyCharm2025.9").1);
    }
}

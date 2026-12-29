//! Running tools inside Linux on Windows. A folder under `\\wsl.localhost` runs there by itself, and a person can
//! pick WSL for any other folder with [`use_for`]. On Mac and Linux everything here answers "run it right here".

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// One Linux installed under Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Distro {
    pub name: String,
    /// The one `wsl` starts when none is named.
    pub default: bool,
    /// Running or Stopped, in the words of the person's own Windows language.
    pub state: String,
    /// 1 or 2. Memory checks and debuggers need 2.
    pub version: u32,
}

/// Where a tool runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Here,
    Wsl(String),
}

/// The folders where the person picked WSL, and which Linux they picked.
static PICKED: Mutex<BTreeMap<PathBuf, String>> = Mutex::new(BTreeMap::new());

/// Run everything for this folder, and the folders in it, inside `distro`. `None` goes back to the normal rule.
pub fn use_for(folder: &Path, distro: Option<&str>) {
    let mut picked = PICKED.lock().unwrap_or_else(PoisonError::into_inner);
    match distro {
        Some(name) => picked.insert(folder.to_path_buf(), name.to_string()),
        None => picked.remove(folder),
    };
}

/// Where tools for this folder run.
pub fn place_of(folder: &Path) -> Place {
    if !cfg!(windows) {
        return Place::Here;
    }
    if let Some((distro, _)) = split_unc(&folder.to_string_lossy()) {
        return Place::Wsl(distro);
    }
    let picked = PICKED.lock().unwrap_or_else(PoisonError::into_inner);
    // The deepest picked folder wins.
    folder
        .ancestors()
        .find_map(|f| picked.get(f))
        .map_or(Place::Here, |d| Place::Wsl(d.clone()))
}

/// The installed distributions. Empty on Mac and Linux, and when WSL is not set up.
pub fn distributions() -> Vec<Distro> {
    if !cfg!(windows) {
        return Vec::new();
    }
    let mut cmd = Command::new("wsl.exe");
    crate::proc::quiet(&mut cmd)
        .args(["--list", "--verbose"])
        .stdout(Stdio::piped());
    cmd.output()
        .map(|out| read_list(&utf16(&out.stdout)))
        .unwrap_or_default()
}

/// `wsl.exe` writes UTF-16 to a pipe, except when WSL_UTF8 is set.
fn utf16(bytes: &[u8]) -> String {
    if !bytes.contains(&0) {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| u16::from_le_bytes(pair))
        .collect();
    String::from_utf16_lossy(&units)
}

/// Reads the table of `wsl --list --verbose`. The header is translated on some machines, so only its place counts.
fn read_list(text: &str) -> Vec<Distro> {
    let rows = text.trim_start_matches('\u{feff}').lines().skip(1);
    rows.filter_map(|row| {
        let default = row.trim_start().starts_with('*');
        let mut words = row.trim_start().trim_start_matches('*').split_whitespace();
        let name = words.next()?.to_string();
        let mut rest: Vec<&str> = words.collect();
        let version = rest.pop()?.parse().ok()?;
        // Docker's own helpers are not a place to write C in.
        (!name.starts_with("docker-desktop")).then(|| Distro {
            name,
            default,
            state: rest.join(" "),
            version,
        })
    })
    .collect()
}

/// `\\wsl.localhost\Ubuntu\home\me` is `("Ubuntu", "/home/me")`.
fn split_unc(path: &str) -> Option<(String, String)> {
    let path = path.replace('/', "\\");
    // Rust's canonicalize writes \\?\UNC\server\share.
    let rest = path
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| path.strip_prefix(r"\\"))?;
    let (server, rest) = rest.split_once('\\')?;
    if !server.eq_ignore_ascii_case("wsl.localhost") && !server.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let (distro, inside) = rest.split_once('\\').unwrap_or((rest, ""));
    (!distro.is_empty()).then(|| {
        (
            distro.to_string(),
            format!("/{}", inside.replace('\\', "/")),
        )
    })
}

/// The Linux path for a Windows one: `C:\work` is `/mnt/c/work`, `\\wsl.localhost\Ubuntu\home` is `/home`.
/// A relative path only gets its slashes turned. `None` for a network path that is not WSL's.
pub fn to_linux(path: &Path) -> Option<String> {
    let text = path.to_string_lossy();
    if let Some((_, inside)) = split_unc(&text) {
        return Some(inside);
    }
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    if let [drive, b':', rest @ ..] = text.as_bytes()
        && drive.is_ascii_alphabetic()
    {
        let rest = String::from_utf8_lossy(rest).replace('\\', "/");
        let full = format!(
            "/mnt/{}/{}",
            (*drive as char).to_ascii_lowercase(),
            rest.trim_start_matches('/')
        );
        return Some(full.trim_end_matches('/').to_string());
    }
    if text.starts_with(r"\\") {
        return None;
    }
    Some(text.replace('\\', "/"))
}

/// The Windows path for a Linux one inside `distro`: `/mnt/c/work` is `C:\work`, `/home/me` is
/// `\\wsl.localhost\Ubuntu\home\me`. A relative path only gets its slashes turned.
pub fn to_windows(distro: &str, path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("/mnt/") {
        let (drive, inside) = rest.split_once('/').unwrap_or((rest, ""));
        if drive.len() == 1 && drive.as_bytes()[0].is_ascii_alphabetic() {
            return PathBuf::from(format!(
                "{}:\\{}",
                drive.to_ascii_uppercase(),
                inside.replace('/', "\\")
            ));
        }
    }
    let turned = path.replace('/', "\\");
    if path.starts_with('/') {
        return PathBuf::from(format!(r"\\wsl.localhost\{distro}{turned}"));
    }
    PathBuf::from(turned)
}

/// A command ready to start, and the one that ends its Linux side.
pub struct Ready {
    pub(crate) cmd: Command,
    pub(crate) stop: Option<Command>,
}

impl From<Command> for Ready {
    fn from(cmd: Command) -> Ready {
        Ready { cmd, stop: None }
    }
}

impl Place {
    /// `program` and `args` as the tool's own side writes them. Use [`Place::path`] for paths.
    pub fn command(
        &self,
        program: &str,
        args: &[String],
        cwd: &Path,
        env: &[(String, String)],
    ) -> Ready {
        match self {
            Place::Here => {
                let mut cmd = Command::new(program);
                cmd.args(args).envs(env.iter().map(|(k, v)| (k, v)));
                if !cwd.as_os_str().is_empty() {
                    cmd.current_dir(cwd);
                }
                cmd.into()
            }
            Place::Wsl(distro) => {
                let words: Vec<String> = std::iter::once(program)
                    .chain(args.iter().map(String::as_str))
                    .map(quote)
                    .collect();
                wrap(distro, &words.join(" "), cwd, env)
            }
        }
    }

    /// A whole shell line, as typed in a terminal.
    pub fn shell(&self, line: &str, cwd: &Path, env: &[(String, String)]) -> Ready {
        match self {
            Place::Wsl(distro) => wrap(distro, &format!("sh -c {}", quote(line)), cwd, env),
            #[cfg(windows)]
            Place::Here => {
                use std::os::windows::process::CommandExt;
                let mut ready = self.command("cmd.exe", &[], cwd, env);
                // cmd reads its line by its own rules, so it must arrive unquoted by us.
                ready.cmd.raw_arg(format!("/D /S /C \"{line}\""));
                ready
            }
            #[cfg(not(windows))]
            Place::Here => self.command("/bin/sh", &["-c".to_string(), line.to_string()], cwd, env),
        }
    }

    /// How a tool running in this place names `path`.
    pub fn path(&self, path: &Path) -> String {
        match self {
            Place::Here => path.to_string_lossy().into_owned(),
            Place::Wsl(_) => to_linux(path).unwrap_or_else(|| path.to_string_lossy().into_owned()),
        }
    }

    /// How we open a path that a tool in this place printed.
    pub fn back(&self, path: &str) -> PathBuf {
        match self {
            Place::Here => PathBuf::from(path),
            Place::Wsl(distro) => to_windows(distro, path),
        }
    }

    /// A new file name in the temporary folder: how that side names it, and how we open it.
    pub(crate) fn temp(&self, ending: &str) -> (String, PathBuf) {
        let name = format!("{}.{ending}", fresh());
        match self {
            Place::Here => {
                let path = std::env::temp_dir().join(name);
                (path.to_string_lossy().into_owned(), path)
            }
            Place::Wsl(_) => (format!("/tmp/{name}"), self.back(&format!("/tmp/{name}"))),
        }
    }

    /// Is this tool installed there?
    pub fn has(&self, tool: &str) -> bool {
        self.find(tool).is_some()
    }

    /// The full path of a tool, as that side names it.
    pub fn find(&self, tool: &str) -> Option<String> {
        match self {
            Place::Here => {
                let name = if cfg!(windows) && !tool.ends_with(".exe") {
                    format!("{tool}.exe")
                } else {
                    tool.to_string()
                };
                let paths = std::env::var_os("PATH")?;
                std::env::split_paths(&paths)
                    .map(|p| p.join(&name))
                    .find(|p| p.is_file())
                    .map(|p| p.to_string_lossy().into_owned())
            }
            Place::Wsl(_) => self.ask(&format!("command -v {}", quote(tool))),
        }
    }

    /// One short question to a shell there. Empty output is `None`.
    pub(crate) fn ask(&self, line: &str) -> Option<String> {
        let mut ready = self.shell(line, Path::new(""), &[]);
        let out = crate::proc::quiet(&mut ready.cmd)
            .stdout(Stdio::piped())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !text.is_empty()).then_some(text)
    }
}

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A name no other run of ours uses.
pub(crate) fn fresh() -> String {
    format!(
        "kernel-cdev-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// `line` in a Linux session of its own. `wsl.exe` is only a messenger: ending it leaves the Linux side running, so
/// the session writes its number down and `stop` ends the whole session by that number.
fn wrap(distro: &str, line: &str, cwd: &Path, env: &[(String, String)]) -> Ready {
    let note = format!("/tmp/{}.pid", fresh());
    let mut script = format!("echo $$ > {note}; ");
    if let Some(folder) = to_linux(cwd).filter(|f| !f.is_empty()) {
        script += &format!("cd {} || {{ rm -f {note}; exit 127; }}; ", quote(&folder));
    }
    for (name, value) in env {
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            script += &format!("export {name}={}; ", quote(value));
        }
    }
    script += &format!("{line}; code=$?; rm -f {note}; exit $code");
    let mut stop = wsl(distro);
    // The minus means the whole group. No `--` before it: Ubuntu's sh does not know that one.
    stop.args([
        "sh",
        "-c",
        &packed(&format!("read p < {note} && kill -9 -$p; rm -f {note}")),
    ]);
    let mut cmd = wsl(distro);
    cmd.args(["setsid", "-w", "sh", "-c", &packed(&script)]);
    Ready {
        cmd,
        stop: Some(stop),
    }
}

fn wsl(distro: &str) -> Command {
    let mut cmd = Command::new("wsl.exe");
    // --exec hands over the words without a login shell in between.
    cmd.args(["-d", distro, "--exec"]);
    cmd
}

/// The script with nothing in it that Windows or `wsl.exe` could read as its own: letters, spaces and octal escapes.
fn packed(script: &str) -> String {
    let mut octal = String::with_capacity(script.len() * 4);
    for byte in script.bytes() {
        // Letters and digits stay, so the line is short. A digit after an escape could join it, so digits are escaped.
        if byte.is_ascii_alphabetic() || matches!(byte, b' ' | b'/' | b'.' | b'-' | b'_') {
            octal.push(byte as char);
        } else {
            octal.push_str(&format!("\\{byte:03o}"));
        }
    }
    // printf %b reads \0ooo, and the quotes below are single ones, which both sides leave alone.
    format!("eval \"$(printf '{octal}')\"")
}

/// One word for a POSIX shell.
pub fn quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+=:,@".contains(&b))
    {
        return word.to_string();
    }
    format!("'{}'", word.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_go_both_ways() {
        for (windows, linux) in [
            (r"C:\Users\sam\course", "/mnt/c/Users/sam/course"),
            (
                r"\\wsl.localhost\Ubuntu\home\sam\asgn1\main.c",
                "/home/sam/asgn1/main.c",
            ),
        ] {
            assert_eq!(to_linux(Path::new(windows)).as_deref(), Some(linux));
            assert_eq!(to_windows("Ubuntu", linux), PathBuf::from(windows));
        }
        assert_eq!(
            to_linux(Path::new(r"\\wsl$\Debian\tmp")).as_deref(),
            Some("/tmp")
        );
        assert_eq!(
            to_linux(Path::new(r"\\?\UNC\wsl.localhost\Ubuntu\home")).as_deref(),
            Some("/home")
        );
        assert_eq!(
            to_linux(Path::new(r"\\?\D:\a b")).as_deref(),
            Some("/mnt/d/a b")
        );
        assert_eq!(
            to_linux(Path::new(r"src\main.c")).as_deref(),
            Some("src/main.c")
        );
        assert_eq!(to_linux(Path::new(r"\\server\share\x")), None);
        assert_eq!(
            to_windows("Ubuntu", "/mnt/data/x"),
            PathBuf::from(r"\\wsl.localhost\Ubuntu\mnt\data\x")
        );
        assert_eq!(split_unc(r"\\wsl.localhost\"), None);
    }

    #[test]
    fn the_list_reads_in_any_language() {
        let text = "  NAME              STATE           VERSION\r\n* Ubuntu            Running         2\r\n  docker-desktop    Stopped         2\r\n  Debian            Wird ausgeführt 1\r\n";
        let list = read_list(text);
        assert_eq!(list.len(), 2);
        assert_eq!(
            list[0],
            Distro {
                name: "Ubuntu".into(),
                default: true,
                state: "Running".into(),
                version: 2
            }
        );
        assert_eq!(
            (
                list[1].name.as_str(),
                list[1].state.as_str(),
                list[1].version
            ),
            ("Debian", "Wird ausgeführt", 1)
        );
        let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(read_list(&utf16(&wide)), list);
        assert!(read_list("").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_packed_script_means_the_same_to_a_shell() {
        let script = format!(
            "printf '%s|' {} {} {}",
            quote("it's $HOME"),
            quote("a\\b \"c\""),
            quote("50% é")
        );
        let out = Command::new("sh")
            .args(["-c", &packed(&script)])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "it's $HOME|a\\b \"c\"|50% é|"
        );
    }

    #[test]
    fn a_linux_folder_runs_in_linux_only_on_windows() {
        let folder = Path::new(r"\\wsl.localhost\Ubuntu\home\sam");
        let expect = if cfg!(windows) {
            Place::Wsl("Ubuntu".into())
        } else {
            Place::Here
        };
        assert_eq!(place_of(folder), expect);
    }

    /// Real Windows with a real Linux beside it. Everywhere else this says why it did nothing.
    #[test]
    fn real_wsl_runs_stops_and_keeps_the_words() {
        let Some(distro) = distributions().into_iter().find(|d| d.default) else {
            println!("skipped: no WSL here");
            return;
        };
        let place = Place::Wsl(distro.name.clone());
        let words = ["it's", "a\\b", "\"two words\"", "$HOME", "100%", ""].map(String::from);
        let mut got = Vec::new();
        let ready = place.command(
            "printf",
            &[&["<%s>\\n".to_string()], &words[..]].concat(),
            Path::new(r"\\wsl.localhost\x\tmp"),
            &[("A_B".into(), "x y".into())],
        );
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let ended = crate::proc::run(ready, "", true, &cancel, &mut |_, l| {
            got.push(l.to_string())
        })
        .unwrap();
        assert_eq!(ended.code, 0, "{got:?}");
        assert_eq!(got, words.map(|w| format!("<{w}>")));

        // Stopping our side must stop the Linux side too.
        let mark = format!("{}.7", 40000 + std::process::id() % 1000);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let later = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            later.store(true, Ordering::Relaxed);
        });
        let ended = crate::proc::run(
            place.command("sleep", std::slice::from_ref(&mark), Path::new(""), &[]),
            "",
            true,
            &cancel,
            &mut |_, _| {},
        )
        .unwrap();
        assert!(ended.cancelled);
        assert_eq!(
            place.ask(&format!("pgrep -x sleep -a | grep {mark}; true")),
            None
        );
        assert!(place.has("sh"));
        assert!(!place.has("no-such-tool-here"));
    }
}

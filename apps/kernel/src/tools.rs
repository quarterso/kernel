//! The programs Kernel works with, and which of them are on this computer. Nothing is installed from here.

use std::path::PathBuf;
use std::time::Duration;

use quarter_engine::process::ProcessRunner;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Agent,
    Code,
    Build,
    Host,
    Run,
}

impl Kind {
    pub const ALL: [(Kind, &'static str); 5] = [(Kind::Agent, "Coding agents"), (Kind::Code, "Languages"), (Kind::Build, "Build and check"), (Kind::Host, "Git and hosting"), (Kind::Run, "Containers and data")];
}

#[derive(Debug, Clone, Copy)]
pub struct Tool {
    pub program: &'static str,
    pub name: &'static str,
    pub kind: Kind,
    /// What Kernel does with it, now.
    pub does: &'static str,
    /// The argument that makes it say its version.
    version: &'static str,
}

const fn tool(program: &'static str, name: &'static str, kind: Kind, does: &'static str, version: &'static str) -> Tool {
    Tool { program, name, kind, does, version }
}

/// Only what Kernel really uses. A tool is added here together with the code that uses it.
pub const TOOLS: &[Tool] = &[
    tool("claude", "Claude Code", Kind::Agent, "Runs beside your code. Every turn is on the timeline", "--version"),
    tool("codex", "Codex", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("copilot", "GitHub Copilot", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("opencode", "OpenCode", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("gemini", "Gemini CLI", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("qwen", "Qwen Code", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("grok", "Grok Build", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("cursor-agent", "Cursor CLI", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("goose", "Goose", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("amp", "Amp", Kind::Agent, "Runs beside your code, with your own login", "version"),
    tool("crush", "Crush", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("cline", "Cline", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("kiro-cli", "Kiro", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("droid", "Factory Droid", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("aider", "Aider", Kind::Agent, "Runs beside your code, with your own login", "--version"),
    tool("clangd", "clangd", Kind::Code, "Errors and completion in C and C++", "--version"),
    tool("rust-analyzer", "rust-analyzer", Kind::Code, "Errors and completion in Rust", "--version"),
    tool("basedpyright-langserver", "basedpyright", Kind::Code, "Errors and completion in Python", ""),
    tool("typescript-language-server", "TypeScript", Kind::Code, "Errors and completion in TypeScript and JavaScript", "--version"),
    tool("gopls", "gopls", Kind::Code, "Errors and completion in Go", "version"),
    tool("make", "Make", Kind::Build, "Its targets are under Run", "--version"),
    tool("cargo", "Cargo", Kind::Build, "Build, run and test are under Run", "--version"),
    tool("npm", "npm", Kind::Build, "package.json scripts are under Run", "--version"),
    tool("clang", "clang", Kind::Build, "Builds C and C++", "--version"),
    tool("git", "Git", Kind::Host, "Changes, history, branches, who wrote a line", "--version"),
    tool("gh", "GitHub", Kind::Host, "Pull requests, issues and checks", "--version"),
    tool("glab", "GitLab", Kind::Host, "Merge requests, issues and pipelines", "--version"),
    tool("docker", "Docker", Kind::Run, "Containers of this project", "--version"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    pub version: String,
}

/// Where installers put programs without adding the folder to PATH. Claude Code's own installer is one.
fn usual_folders() -> Vec<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let mut v: Vec<PathBuf> = home.iter().flat_map(|h| [h.join(".local/bin"), h.join(".cargo/bin"), h.join("go/bin")]).collect();
    if cfg!(windows) {
        v.extend(var("APPDATA").map(|a| a.join("npm")));
        v.push("C:/Program Files/LLVM/bin".into());
    } else {
        v.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    v
}

/// Looks a program up on PATH, as the shell would, and then where installers usually put it.
pub fn which(program: &str) -> Option<PathBuf> {
    which_in(&std::env::var_os("PATH").unwrap_or_default(), program)
}

/// The same on a PATH given: only its absolute folders count, so a `.` or an empty entry never leads into a project (A38).
pub fn which_in(path: &std::ffi::OsStr, program: &str) -> Option<PathBuf> {
    let endings: Vec<String> = if cfg!(windows) { std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into()).split(';').map(str::to_lowercase).collect() } else { vec![String::new()] };
    std::env::split_paths(path).chain(usual_folders()).filter(|d| d.is_absolute()).flat_map(|d| endings.iter().map(move |e| d.join(format!("{program}{e}"))).collect::<Vec<_>>()).find(|p| runs(p))
}

#[cfg(unix)]
fn runs(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runs(p: &std::path::Path) -> bool {
    p.is_file()
}

/// The full path of a program, from PATH's absolute folders and the usual install folders: never a project's folder.
/// Kernel starts gh, glab and the other helpers by this path, never by a bare name (audit A38).
pub fn absolute(program: &str) -> Result<String, String> {
    which(program).map(|p| p.to_string_lossy().into_owned()).ok_or_else(|| format!("{program} is not on this computer."))
}

pub fn look(t: &Tool) -> Option<Found> {
    let path = which(t.program)?;
    if t.version.is_empty() {
        return Some(Found { path, version: String::new() });
    }
    // A stand-in, such as rustup's for a part that was never installed, is on PATH but does not run.
    let out = ProcessRunner::new(path.to_string_lossy()).with_timeout(Duration::from_secs(8)).run(&[t.version.to_string()]).ok().filter(|o| o.exit.code() == 0)?;
    Some(Found { version: number(&out.stdout), path })
}

/// The first thing in a version text that looks like a version.
fn number(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c == ',' || c == '(')
        .map(|w| w.trim_start_matches(|c: char| !c.is_ascii_digit()))
        .find(|w| w.contains('.') && w.starts_with(|c: char| c.is_ascii_digit()))
        .map(|w| w.trim_end_matches(|c: char| !c.is_ascii_alphanumeric()).chars().take(16).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_found_in_what_tools_really_print() {
        assert_eq!(number("git version 2.54.0.windows.1"), "2.54.0.windows.1");
        assert_eq!(number("Docker version 28.5.1, build e180ab8"), "28.5.1");
        assert_eq!(number("Ubuntu clangd version 21.1.8 (6ubuntu1)\nFeatures: linux"), "21.1.8");
        assert_eq!(number("gh version 2.88.0 (2026-11-01)"), "2.88.0");
        assert_eq!(number("no version here"), "");
    }

    #[test]
    fn git_is_on_this_computer_and_nonsense_is_not() {
        assert!(look(TOOLS.iter().find(|t| t.program == "git").unwrap()).unwrap().version.starts_with(|c: char| c.is_ascii_digit()));
        assert!(which("no-such-program-kernel").is_none());
    }
}

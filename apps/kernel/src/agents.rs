//! The coding agents Kernel can run beside the code: how each one starts, takes first words, goes on with an earlier
//! session, and is given Kernel's own tools. Each is the person's own program with the person's own login.
//!
//! Every line was read in the maker's docs or source on 2026-12-13. Codex was started with them, up to its
//! sign-in. No agent was tried through a whole session yet.

use std::path::Path;

use serde_json::json;

use crate::get::System;

/// How an agent takes the words to begin with, in its own window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    /// These arguments, with `{}` for the words.
    Args(&'static [&'static str]),
    /// It has no way for that: Kernel puts the words in its box once it runs.
    Box,
}

/// How an agent gets a server of tools for one run, so nothing is written in its settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Once {
    /// `--mcp-config FILE` with the usual JSON.
    File(&'static str),
    /// `-c key=value` in TOML's words.
    Codex,
    /// One argument: a name, and the line that starts the server.
    Goose,
    /// JSON in a variable.
    OpenCode,
    /// Only by its own settings: [`Agent::add_line`].
    No,
}

#[derive(Debug, Clone, Copy)]
pub struct Agent {
    /// The program, which is also its name in Kernel's settings.
    pub program: &'static str,
    pub name: &'static str,
    /// Arguments of every start.
    always: &'static [&'static str],
    pub first: First,
    /// `{}` is the session.
    resume: Option<&'static [&'static str]>,
    once: Once,
    /// The agent's own command to add a server for good, with `{}` for the line that starts it.
    add: Option<&'static str>,
    /// npm's name for it, or winget's. Makers' scripts are not run from here.
    npm: Option<&'static str>,
    winget: Option<&'static str>,
    brew: Option<&'static str>,
    /// What a person should know before they start it.
    pub note: &'static str,
}

const fn agent(program: &'static str, name: &'static str, first: First, resume: Option<&'static [&'static str]>, once: Once, add: Option<&'static str>) -> Agent {
    Agent { program, name, always: &[], first, resume, once, add, npm: None, winget: None, brew: None, note: "" }
}

pub const AGENTS: &[Agent] = &[
    Agent { npm: Some("@anthropic-ai/claude-code"), winget: Some("Anthropic.ClaudeCode"), brew: Some("--cask claude-code"), ..agent("claude", "Claude Code", First::Args(&["{}"]), Some(&["--resume", "{}"]), Once::File("--mcp-config"), Some("claude mcp add kernel -- {}")) },
    Agent { npm: Some("@openai/codex"), winget: Some("OpenAI.Codex"), brew: Some("--cask codex"), ..agent("codex", "Codex", First::Args(&["{}"]), Some(&["resume", "{}"]), Once::Codex, Some("codex mcp add kernel -- {}")) },
    Agent { npm: Some("@github/copilot"), winget: Some("GitHub.Copilot"), brew: Some("copilot-cli"), ..agent("copilot", "GitHub Copilot", First::Args(&["-i", "{}"]), Some(&["--resume={}"]), Once::No, Some("copilot mcp add kernel -- {}")) },
    Agent { npm: Some("@opencode/cli"), brew: Some("anomalyco/tap/opencode-v2"), ..agent("opencode", "OpenCode", First::Args(&["--prompt", "{}"]), Some(&["--session", "{}"]), Once::OpenCode, Some("opencode mcp add kernel --global -- {}")) },
    Agent { npm: Some("@google/gemini-cli"), brew: Some("gemini-cli"), note: "For company plans and paid keys. Google moved private accounts to another tool in June.", ..agent("gemini", "Gemini CLI", First::Args(&["-i", "{}"]), Some(&["--resume", "{}"]), Once::No, Some("gemini mcp add --scope user kernel {}")) },
    Agent { npm: Some("@qwen-code/qwen-code"), brew: Some("qwen-code"), ..agent("qwen", "Qwen Code", First::Args(&["-i", "{}"]), Some(&["--resume", "{}"]), Once::File("--mcp-config"), Some("qwen mcp add --scope user kernel {}")) },
    Agent { brew: Some("--cask grok-build"), ..agent("grok", "Grok Build", First::Args(&["{}"]), Some(&["--resume", "{}"]), Once::No, Some("grok mcp add kernel -- {}")) },
    Agent { brew: Some("--cask cursor-cli"), note: "Cursor is called Grok Build now. This is the older program.", ..agent("cursor-agent", "Cursor CLI", First::Args(&["{}"]), Some(&["--resume={}"]), Once::No, None) },
    Agent { brew: Some("block-goose-cli"), ..agent("goose", "Goose", First::Args(&["run", "-s", "-t", "{}"]), Some(&["session", "--resume", "--session-id", "{}"]), Once::Goose, None) },
    Agent { npm: Some("@ampcode/cli"), brew: Some("ampcode/tap/ampcode"), ..agent("amp", "Amp", First::Box, None, Once::No, Some("amp mcp add kernel -- {}")) },
    Agent { npm: Some("@charmland/crush"), winget: Some("charmbracelet.crush"), brew: Some("charmbracelet/tap/crush"), ..agent("crush", "Crush", First::Box, Some(&["--session", "{}"]), Once::No, None) },
    // Without these it edits and runs commands without asking.
    Agent { always: &["-i", "--auto-approve", "false"], npm: Some("cline"), ..agent("cline", "Cline", First::Args(&["{}"]), Some(&["--id", "{}"]), Once::No, Some("cline mcp add kernel --yes -- {}")) },
    Agent { always: &["chat"], brew: Some("kiro-cli"), ..agent("kiro-cli", "Kiro", First::Args(&["{}"]), Some(&["--resume-id", "{}"]), Once::No, None) },
    Agent { npm: Some("droid"), brew: Some("--cask droid"), ..agent("droid", "Factory Droid", First::Args(&["{}"]), Some(&["--resume", "{}"]), Once::No, None) },
    Agent { note: "It has had no new version since February, and takes no tools.", ..agent("aider", "Aider", First::Box, None, Once::No, None) },
];

pub fn find(program: &str) -> Option<&'static Agent> {
    AGENTS.iter().find(|a| a.program == program)
}

/// What an agent starts with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Start {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// Words that could not be given at the start: they go into its box, and the person presses Enter.
    pub then_type: Option<String>,
}

/// Kernel's own server of tools for one project: the program, and what it is started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl Server {
    pub fn new(cli: &Path, root: &Path, engine: &str) -> Server {
        Server { program: cli.to_string_lossy().into_owned(), args: vec!["mcp".into(), "--repo".into(), root.to_string_lossy().into_owned()], env: vec![("QUARTER_BIN".into(), engine.into())] }
    }

    pub fn json(&self) -> serde_json::Value {
        let env: serde_json::Map<String, serde_json::Value> = self.env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        json!({"mcpServers": {"kernel": {"command": self.program, "args": self.args, "env": env}}})
    }

    /// As one line for a shell, with quotes where a space asks for them.
    pub fn line(&self) -> String {
        let quoted = |s: &String| if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./\\:".contains(c)) { s.clone() } else { format!("\"{s}\"") };
        std::iter::once(&self.program).chain(&self.args).map(quoted).collect::<Vec<_>>().join(" ")
    }
}

impl Agent {
    /// The arguments to start it. `file` is where the caller put [`Server::json`], for the agents that read a file.
    /// `plain` leaves out everything with words or quotes in it: npm's starters on Windows are batch files, and
    /// Windows would read such arguments as commands.
    pub fn start(&self, words: Option<&str>, session: Option<&str>, tools: Option<(&Server, &Path)>, plain: bool) -> Start {
        let mut s = Start { args: self.always.iter().map(|a| a.to_string()).collect(), ..Start::default() };
        let fill = |list: &[&str], with: &str| list.iter().map(|a| a.replace("{}", with)).collect::<Vec<_>>();
        if let (Some((server, file)), false) = (tools, plain) {
            match self.once {
                Once::File(flag) => s.args.extend([flag.to_string(), file.to_string_lossy().into_owned()]),
                Once::Codex => {
                    // A TOML string in double quotes is written like one of JSON.
                    s.args.extend(["-c".into(), format!("mcp_servers.kernel.command={}", json!(server.program)), "-c".into(), format!("mcp_servers.kernel.args={}", json!(server.args))]);
                    s.args.extend(server.env.iter().flat_map(|(k, v)| ["-c".into(), format!("mcp_servers.kernel.env.{k}={}", json!(v))]));
                }
                Once::Goose if words.is_some() || session.is_some() => {} // Added below: it belongs to the command after it.
                Once::OpenCode => {
                    let command: Vec<&String> = std::iter::once(&server.program).chain(&server.args).collect();
                    let env: serde_json::Map<String, serde_json::Value> = server.env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
                    s.env.push(("OPENCODE_CONFIG_CONTENT".into(), json!({"mcp": {"servers": {"kernel": {"type": "local", "command": command, "environment": env}}}}).to_string()));
                    s.args.push("--standalone".into());
                }
                Once::Goose | Once::No => {}
            }
        }
        // A session's name comes from a file's name. One that looks like an option is none.
        if let (Some(id), Some(how)) = (session.filter(|id| !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))), self.resume) {
            s.args.extend(fill(how, id));
        } else if let Some(w) = words {
            match self.first {
                First::Args(how) if !plain => {
                    // Words that begin with a dash would be read as an option.
                    s.args.extend(fill(how, &if w.starts_with('-') { format!(" {w}") } else { w.to_string() }));
                }
                _ => s.then_type = Some(w.to_string()),
            }
        } else if self.program == "goose" {
            s.args.push("session".into());
        }
        if let (Once::Goose, Some((server, _)), false) = (self.once, tools, plain) {
            let env: String = server.env.iter().map(|(k, v)| format!("{k}={v} ")).collect();
            s.args.extend(["--with-extension".into(), format!("kernel:{env}{}", server.line())]);
        }
        s
    }

    /// Whether Kernel's tools come along by themselves at each start.
    pub fn takes_tools(&self) -> bool {
        self.once != Once::No
    }

    /// The line that gives this agent Kernel's tools for good, for the person to run.
    pub fn add_line(&self, server: &Server) -> Option<String> {
        self.add.map(|a| a.replace("{}", &server.line()))
    }

    /// How to get it: with the system's own installer, or npm.
    pub fn get(&self, on: System, has: impl Fn(&str) -> bool) -> Option<crate::get::Get> {
        let line = match (on, self.winget, self.brew, self.npm) {
            (System::Windows, Some(id), ..) if has("winget") => format!("winget install --exact --id {id}"),
            (System::Mac, _, Some(b), _) if has("brew") => format!("brew install {b}"),
            (System::Windows, .., Some(n)) if has("npm") => format!("npm install --global {n}"),
            (.., Some(n)) if has("npm") && on != System::Windows => format!("npm install --global --prefix \"$HOME/.local\" {n}"),
            (System::Linux, _, Some(b), _) if has("brew") => format!("brew install {b}"),
            _ => return None,
        };
        Some(crate::get::Get { program: self.program.into(), does: format!("{}, a coding agent with your own login", self.name), line })
    }
}

/// npm makes a batch file for each program on Windows.
pub fn is_batch(program: &Path) -> bool {
    program.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat") || e.eq_ignore_ascii_case("ps1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server::new(Path::new("/opt/Kernel/kernel-cli"), Path::new("/work/my app"), "/opt/quarter")
    }

    #[test]
    fn each_agent_starts_in_its_own_words() {
        let (s, f) = (server(), Path::new("/tmp/t.json"));
        let args = |p: &str, w: Option<&str>, id: Option<&str>| find(p).unwrap().start(w, id, Some((&s, f)), false).args;
        assert_eq!(args("claude", Some("Fix it"), None), ["--mcp-config", "/tmp/t.json", "Fix it"]);
        assert_eq!(args("claude", None, Some("ab-1")), ["--mcp-config", "/tmp/t.json", "--resume", "ab-1"]);
        assert_eq!(args("copilot", Some("Fix it"), None), ["-i", "Fix it"]);
        assert_eq!(args("copilot", None, Some("ab-1")), ["--resume=ab-1"]);
        assert_eq!(args("cline", Some("Fix it"), None), ["-i", "--auto-approve", "false", "Fix it"], "it would not ask otherwise");
        assert_eq!(args("kiro-cli", None, None), ["chat"]);
        let codex = args("codex", Some("Fix it"), None);
        assert_eq!(codex[1], "mcp_servers.kernel.command=\"/opt/Kernel/kernel-cli\"");
        assert_eq!(codex[3], "mcp_servers.kernel.args=[\"mcp\",\"--repo\",\"/work/my app\"]");
        assert_eq!(codex.last().unwrap(), "Fix it");
        assert_eq!(args("goose", Some("Hi"), None), ["run", "-s", "-t", "Hi", "--with-extension", "kernel:QUARTER_BIN=/opt/quarter /opt/Kernel/kernel-cli mcp --repo \"/work/my app\""]);
        assert_eq!(args("goose", None, None)[0], "session");
        let open = find("opencode").unwrap().start(None, None, Some((&s, f)), false);
        assert!(open.env[0].1.contains("\"command\":[\"/opt/Kernel/kernel-cli\",\"mcp\"") && open.args == ["--standalone"]);
    }

    #[test]
    fn words_that_cannot_be_given_wait_for_the_box() {
        let a = find("crush").unwrap().start(Some("Fix it"), None, None, false);
        assert_eq!((a.args.len(), a.then_type.as_deref()), (0, Some("Fix it")));
        // A batch file on Windows gets no words and no quotes at all.
        let s = server();
        let b = find("codex").unwrap().start(Some("a & calc"), None, Some((&s, Path::new("C:\\t.json"))), true);
        assert_eq!((b.args.len(), b.then_type.as_deref()), (0, Some("a & calc")));
        assert!(is_batch(Path::new("C:\\npm\\codex.CMD")) && !is_batch(Path::new("/usr/bin/codex")));
        // Words and sessions are never read as options.
        assert_eq!(find("claude").unwrap().start(Some("--help me"), None, None, false).args, [" --help me"]);
        assert!(find("claude").unwrap().start(None, Some("--evil"), None, false).args.is_empty());
        assert!(find("claude").unwrap().start(None, Some("a b"), None, false).args.is_empty());
    }

    #[test]
    fn every_agent_has_a_name_of_its_own_and_a_way_to_tools() {
        let s = server();
        let mut seen = std::collections::HashSet::new();
        for a in AGENTS {
            assert!(seen.insert(a.program) && a.program.chars().all(|c| c.is_ascii_lowercase() || c == '-'));
            if let Some(l) = a.add_line(&s) {
                assert!(l.contains("kernel-cli mcp --repo \"/work/my app\"") && l.starts_with(a.program), "{l}");
            }
        }
        assert_eq!(find("codex").unwrap().get(System::Linux, |p| p == "npm").unwrap().line, "npm install --global --prefix \"$HOME/.local\" @openai/codex");
        assert!(find("aider").unwrap().get(System::Linux, |_| true).is_none());
    }
}

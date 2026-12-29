//! Tools that a person can give to their coding agent: other services, through the model context protocol (MCP). Kernel
//! lists well known ones with each maker's own address, and the ones that this project already asks for. Adding
//! one runs the agent's own command in the person's terminal; the sign-in happens there, never in Kernel.

use std::path::Path;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// The maker's server on the web.
    Web(&'static str),
    /// An npm package that runs on this computer.
    Npx(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connection {
    pub name: &'static str,
    pub title: &'static str,
    pub does: &'static str,
    /// Whether the service asks the person to sign in.
    pub sign_in: bool,
    way: Way,
}

const fn web(name: &'static str, title: &'static str, does: &'static str, sign_in: bool, at: &'static str) -> Connection {
    Connection { name, title, does, sign_in, way: Way::Web(at) }
}

const fn npx(name: &'static str, title: &'static str, does: &'static str, package: &'static str) -> Connection {
    Connection { name, title, does, sign_in: false, way: Way::Npx(package) }
}

/// Every address was asked and answered on 2026-12-13.
pub const CONNECTIONS: &[Connection] = &[
    web("github", "GitHub", "Issues, pull requests and code of your repositories", true, "https://api.githubcopilot.com/mcp/"),
    npx("playwright", "Playwright", "Uses your web page in a real browser and tells what it saw", "@playwright/mcp@latest"),
    npx("chrome-devtools", "Chrome DevTools", "Console, network and speed of a web page", "chrome-devtools-mcp@latest"),
    npx("context7", "Context7", "The newest docs of the libraries you use", "@upstash/context7-mcp@latest"),
    web("deepwiki", "DeepWiki", "Answers about any public GitHub repository", false, "https://mcp.deepwiki.com/mcp"),
    web("microsoft-learn", "Microsoft Learn", "Docs for .NET, Azure and Windows", false, "https://learn.microsoft.com/api/mcp"),
    web("figma", "Figma", "Designs, to build what was drawn", true, "https://mcp.figma.com/mcp"),
    web("linear", "Linear", "Issues and projects", true, "https://mcp.linear.app/mcp"),
    web("atlassian", "Jira and Confluence", "Issues and pages", true, "https://mcp.atlassian.com/v1/mcp"),
    web("slack", "Slack", "Messages, channels and canvases. Slack lets in only agents it has approved", true, "https://mcp.slack.com/mcp"),
    web("asana", "Asana", "Tasks and projects", true, "https://mcp.asana.com/v2/mcp"),
    web("clickup", "ClickUp", "Tasks, docs and time", true, "https://mcp.clickup.com/mcp"),
    web("monday", "monday.com", "Boards and items", true, "https://mcp.monday.com/mcp"),
    web("miro", "Miro", "Boards and diagrams", true, "https://mcp.miro.com/"),
    web("pagerduty", "PagerDuty", "Incidents and who is on call", true, "https://mcp.pagerduty.com/mcp"),
    web("grafana", "Grafana", "Dashboards, logs and alerts of a running system", true, "https://mcp.grafana.com/mcp"),
    web("box", "Box", "Files and drawings of a company", true, "https://mcp.box.com"),
    web("notion", "Notion", "Pages and tables", true, "https://mcp.notion.com/mcp"),
    web("sentry", "Sentry", "Errors that people ran into", true, "https://mcp.sentry.dev/mcp"),
    web("supabase", "Supabase", "Database, sign-in and storage of a project", true, "https://mcp.supabase.com/mcp"),
    web("vercel", "Vercel", "Deployments and their logs", true, "https://mcp.vercel.com"),
    web("cloudflare-docs", "Cloudflare docs", "Workers, pages and storage", false, "https://docs.mcp.cloudflare.com/mcp"),
    web("neon", "Neon", "Postgres databases and their branches", true, "https://mcp.neon.tech/mcp"),
    web("launchdarkly", "LaunchDarkly", "Switches for parts of a running product", true, "https://mcp.launchdarkly.com/mcp"),
    web("posthog", "PostHog", "What people do in a product", true, "https://mcp.posthog.com/mcp"),
    web("stripe", "Stripe", "Payments, in test mode or live", true, "https://mcp.stripe.com"),
    web("huggingface", "Hugging Face", "Models, data sets and papers", false, "https://huggingface.co/mcp"),
];

impl Connection {
    /// The agent's own command to add it. `None` for an agent whose command for this was not looked up yet. Claude
    /// Code's holds for this project and this person; Codex's for this person. Neither writes into the repository.
    pub fn add_line(&self, agent: &str, windows: bool) -> Option<String> {
        // Windows starts a script only through its own shell.
        let npx = if windows { "cmd /c npx -y" } else { "npx -y" };
        Some(match (agent, self.way) {
            ("claude", Way::Web(at)) => format!("claude mcp add --transport http {} {at}", self.name),
            ("codex", Way::Web(at)) => format!("codex mcp add {} --url {at}", self.name),
            ("claude" | "codex", Way::Npx(p)) => format!("{agent} mcp add {} -- {npx} {p}", self.name),
            _ => return None,
        })
    }
}

/// The names in the project's `.mcp.json`. Claude Code asks before it uses them.
pub fn of_project(root: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(root.join(".mcp.json")).unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or_default();
    v["mcpServers"].as_object().map(|o| o.keys().take(40).cloned().collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_one_plain_command() {
        let find = |n: &str| CONNECTIONS.iter().find(|c| c.name == n).unwrap();
        assert_eq!(find("github").add_line("claude", false).unwrap(), "claude mcp add --transport http github https://api.githubcopilot.com/mcp/");
        assert_eq!(find("playwright").add_line("claude", true).unwrap(), "claude mcp add playwright -- cmd /c npx -y @playwright/mcp@latest");
        assert_eq!(find("linear").add_line("codex", false).unwrap(), "codex mcp add linear --url https://mcp.linear.app/mcp");
        assert!(find("linear").add_line("goose", false).is_none());
        for c in CONNECTIONS {
            assert!(c.add_line("codex", false).unwrap().chars().all(|x| x.is_ascii_alphanumeric() || " -_./@:".contains(x)), "{}", c.name);
            assert!(!matches!(c.way, Way::Web(at) if !at.starts_with("https://")));
        }
    }
}

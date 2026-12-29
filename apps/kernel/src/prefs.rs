//! What can be set in Kernel, beside what every Quarter app shares. The settings window and `kernel-cli settings`
//! both read this list. A setting is here only when something in Kernel does what it says.

use quarter_settings::{Control, Item, Page, Scope, Section};

const fn item(key: &'static str, title: &'static str, about: &'static str, control: Control) -> Item {
    Item { key, title, about, scope: Scope::App, control }
}

pub const PAGES: &[Page] = &[
    Page {
        id: "editor",
        title: "Editor",
        icon: "file-code",
        sections: &[
            Section { title: "Writing", items: &[
                item("editor.complete", "Offer words while you type", "From the language's own server. Ctrl+Space always asks.", Control::Switch { on: true }),
                item("editor.format", "Format when I save", "With the program that your language has: rustfmt, ruff, prettier, gofmt, clang-format and others.", Control::Switch { on: false }),
                item("editor.save", "Save", "Kernel never saves over a file that changed on disk without asking.", Control::Choice(&[("hand", "By hand"), ("leave", "When I leave the window"), ("pause", "A second after I stop")])),
            ] },
            Section { title: "Indents", items: &[
                item("editor.indent", "Indent with", "A project's own settings are in .editorconfig, VS Code or JetBrains files.", Control::Choice(&[("project", "As the project does"), ("spaces", "Spaces"), ("tabs", "Tabs")])),
                item("editor.tab", "Indent width", "", Control::Choice(&[("project", "As the project does"), ("2", "2"), ("4", "4"), ("8", "8")])),
            ] },
            Section { title: "At start", items: &[
                item("window.reopen", "Open the last folder", "Kernel started with nothing to open shows the folder you had open. A folder you have not trusted stays untrusted.", Control::Switch { on: true }),
            ] },
            Section { title: "Around the text", items: &[
                item("editor.map", "Small picture of the file", "At the right edge. Press it to go there.", Control::Switch { on: true }),
                item("editor.blame", "Who last changed this line", "Beside the line you are on, from Git.", Control::Switch { on: true }),
                item("editor.hover", "Explain what the pointer rests on", "", Control::Switch { on: true }),
                item("editor.markdown", "Markdown files show", "The buttons over such a file change this too. The preview loads nothing and runs nothing.", Control::Choice(&[("split", "Source and preview"), ("source", "Source only"), ("preview", "Preview only")])),
            ] },
        ],
    },
    Page {
        id: "terminal",
        title: "Terminal",
        icon: "terminal",
        sections: &[Section { title: "Shell", items: &[
            item("terminal.shell", "Program", "For new terminals. Tasks run in the system's own shell.", Control::Text { hint: "The one you use now" }),
            #[cfg(windows)]
            item("window.tray", "Stay beside the clock when I close the window", "What runs in the terminals goes on. The icon beside the clock opens Kernel again. Its menu has Quit, which ends it.", Control::Switch { on: true }),
            item("terminal.history", "Lines kept", "How far back a terminal scrolls.", Control::Choice(&[("10000", "10,000"), ("50000", "50,000"), ("1000", "1,000")])),
        ] }],
    },
    Page {
        id: "agent",
        title: "Coding agents",
        icon: "sparkles",
        sections: &[Section { title: "The agent beside your code", items: &[
            item("agent.which", "Agent", "Each is your own program, with your own login and plan.", Control::Choice(&[("claude", "Claude Code"), ("codex", "Codex"), ("copilot", "GitHub Copilot"), ("opencode", "OpenCode"), ("gemini", "Gemini CLI"), ("qwen", "Qwen Code"), ("grok", "Grok Build"), ("cursor-agent", "Cursor CLI"), ("goose", "Goose"), ("amp", "Amp"), ("crush", "Crush"), ("cline", "Cline"), ("kiro-cli", "Kiro"), ("droid", "Factory Droid"), ("aider", "Aider")])),
            item("agent.program", "Program", "Found by itself in the usual places. Fill it in if yours is somewhere else.", Control::Text { hint: "Found by itself" }),
            item("agent.tools", "Give it Kernel's tools", "It can read the timeline, problems and tasks, and take a checkpoint. It can never put files back.", Control::Switch { on: true }),
            item("agent.why", "Why is this line here", "Reads the files of Claude Code and Codex on this computer, so a line shows what was asked for it. Nothing is sent anywhere.", Control::Switch { on: true }),
            item("agent.connect", "Every turn on the timeline", "For Claude Code: two hooks in this project's own settings of it. You see them first. Other agents: take a checkpoint yourself.", Control::Button { label: "Connect…", action: "agent.connect" }),
        ] }],
    },
    Page {
        id: "checkpoints",
        title: "Checkpoints",
        icon: "history",
        sections: &[Section { title: "What is kept", items: &[item("checkpoints.ignored", "Also keep what Git ignores", "Copies of .env files and local databases, on this computer only. Without them a put-back leaves those files alone.", Control::Switch { on: true })] }],
    },
    Page { id: "languages", title: "Languages and tools", icon: "braces", sections: &[Section { title: "Looking for them", items: &[item("tools.look", "Programs on this computer", "Kernel looks when it starts. Look again after you install one.", Control::Button { label: "Look again", action: "tools.look" })] }] },
    Page { id: "trust", title: "Trusted folders", icon: "shield-check", sections: &[] },
    Page { id: "suite", title: "Quarter apps", icon: "package", sections: &[] },
    Page { id: "about", title: "About", icon: "info", sections: &[] },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_has_one_key_of_its_own() {
        let mut keys: Vec<&str> = quarter_settings::SHARED.iter().chain(PAGES).flat_map(|p| p.sections).flat_map(|s| s.items).map(|i| i.key).collect();
        let all = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), all);
    }
}

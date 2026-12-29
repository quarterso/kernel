//! Opens a project made with VS Code, Cursor, Windsurf or a JetBrains IDE, and
//! reads a person's own editor setup. Reads only: nothing is written and
//! nothing is run. See the README for examples.

mod cargo;
mod cmake;
mod editorconfig;
mod frameworks;
mod glob;
mod io;
mod jetbrains;
mod jsonc;
pub mod keymap;
mod launch;
mod manifests;
pub mod presets;
mod settings;
mod setup;
mod shell;
mod task;
pub mod theme;
mod user;
mod vars;
mod vscode;

pub use glob::Glob;
pub use jsonc::parse_jsonc;
pub use launch::Launch;
pub use settings::{EditorSettings, Eol};
pub use setup::{Folder, LoadOptions, ProjectSetup};
pub use shell::{quote, split_args};
pub use task::{Task, TaskGroup, TaskSource};
pub use user::{UserApp, UserSetup, find_user_setups};
pub use vars::Input;

/// The system a command will run on. It decides overrides, quoting and paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    Mac,
    Linux,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }
}

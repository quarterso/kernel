//! Runs clang-format on the text in the editor. The file on disk is not touched.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::proc;
use crate::wsl::{Place, place_of};

/// Used when the project has no .clang-format.
const DEFAULT: &str = "{BasedOnStyle: LLVM, IndentWidth: 4, ColumnLimit: 100, AllowShortFunctionsOnASingleLine: None}";

/// Which rules a file is formatted by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Style {
    /// For people: the file's path, or "Kernel's default (LLVM, 4 spaces, 100 columns)".
    pub name: String,
    /// The project's own file, when there is one.
    pub file: Option<PathBuf>,
}

/// The nearest .clang-format above the file, or our default.
pub fn style_for(path: &Path) -> Style {
    let folders = path
        .ancestors()
        .skip(1)
        .filter(|f| !f.as_os_str().is_empty());
    let file = folders
        .flat_map(|f| [f.join(".clang-format"), f.join("_clang-format")])
        .find(|f| f.is_file());
    match file {
        Some(file) => Style {
            name: file.display().to_string(),
            file: Some(file),
        },
        None => Style {
            name: "Kernel's default (LLVM, 4 spaces, 100 columns)".into(),
            file: None,
        },
    }
}

/// The formatted text. `path` decides the language and the style, see [`style_for`]. It need not be saved yet.
pub fn clang_format(text: &str, path: &Path) -> Result<String, String> {
    let folder = path.parent().unwrap_or(Path::new(""));
    let place = place_of(folder);
    let tool = find(&place).ok_or_else(|| {
        let how = if cfg!(target_os = "macos") { "brew install clang-format" } else { "sudo apt install clang-format" };
        if matches!(place, Place::Here) && cfg!(windows) {
            "clang-format is not installed. It comes with LLVM for Windows, or pick WSL for this folder.".to_string()
        } else {
            format!("clang-format is not installed. Install it with: {how}")
        }
    })?;
    let style = if style_for(path).file.is_some() {
        "file"
    } else {
        DEFAULT
    };
    let args = [
        format!("--style={style}"),
        format!("--assume-filename={}", place.path(path)),
    ];
    let cwd = if folder.is_dir() {
        folder
    } else {
        Path::new("")
    };
    let (code, out, err) = proc::capture(
        place.command(&tool, &args, cwd, &[]),
        text,
        Duration::from_secs(20),
    )
    .map_err(|e| format!("clang-format did not work: {e}"))?;
    if code != 0 {
        // A mistake in .clang-format is told here, with its line.
        return Err(format!("clang-format did not work: {}", err.trim()));
    }
    let new = String::from_utf8(out)
        .map_err(|_| "clang-format gave back text that is not UTF-8.".to_string())?;
    // An empty answer to a full file can only be a fault, and saving it would lose the work.
    if new.trim().is_empty() && !text.trim().is_empty() {
        return Err("clang-format gave back an empty file, so nothing was changed.".into());
    }
    Ok(new)
}

fn find(place: &Place) -> Option<String> {
    place.find("clang-format").or_else(|| match place {
        Place::Here if cfg!(target_os = "macos") => place.ask("xcrun --find clang-format"),
        // Debian and Ubuntu also ship numbered names only.
        Place::Here => (11..=40)
            .rev()
            .find_map(|n| place.find(&format!("clang-format-{n}"))),
        Place::Wsl(_) => place
            .ask("ls /usr/bin/clang-format-* 2>/dev/null | grep -E '[0-9]$' | sort -V | tail -n 1"),
    })
}

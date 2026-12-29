//! `.editorconfig` files: sections, `root = true` and the walk up the folders.

use std::collections::BTreeMap;
use std::path::Path;

use crate::glob::Glob;
use crate::io;

/// The properties that hold for one file, lower case names, closest file wins.
pub fn properties(file: &Path) -> (BTreeMap<String, String>, Vec<String>) {
    let mut notes = Vec::new();
    let mut found = Vec::new();
    for dir in file.ancestors().skip(1) {
        let path = dir.join(".editorconfig");
        match io::read_text(&path) {
            Ok(Some(text)) => {
                let Ok(rel) = file.strip_prefix(dir) else { continue };
                let rel = rel.to_string_lossy().replace('\\', "/");
                let (root, props) = read(&text, &rel, &mut |n| notes.push(format!("{}: {n}", path.display())));
                found.push(props);
                if root {
                    break;
                }
            }
            Ok(None) => {}
            Err(e) => notes.push(e),
        }
    }
    let mut out = BTreeMap::new();
    for props in found.into_iter().rev() {
        out.extend(props);
    }
    // `unset` takes back what a file further up has said.
    out.retain(|_, v| v != "unset");
    (out, notes)
}

/// One file's say about `rel`, a path below the file's folder.
fn read(text: &str, rel: &str, note: &mut dyn FnMut(String)) -> (bool, Vec<(String, String)>) {
    let mut root = false;
    let mut out = Vec::new();
    // `None` before the first section, then whether the section covers the file.
    let mut section = None;
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(head) = line.strip_prefix('[') {
            let Some(end) = head.rfind(']') else {
                note(format!("line {} has a section that never closes", n + 1));
                section = Some(false);
                continue;
            };
            section = Some(Glob::editorconfig(&head[..end]).map(|g| g.matches_file(rel)).unwrap_or_else(|e| {
                note(format!("line {}: {e}", n + 1));
                false
            }));
            continue;
        }
        let Some((key, value)) = line.split_once(['=', ':']) else { continue };
        let key = key.trim().to_ascii_lowercase();
        let value = uncomment(value).trim().to_ascii_lowercase();
        match section {
            None => root |= key == "root" && value == "true",
            Some(true) => out.push((key, value)),
            Some(false) => {}
        }
    }
    (root, out)
}

/// Older files put comments after a value. No known value holds ` #` or ` ;`.
fn uncomment(v: &str) -> &str {
    let cut = v.char_indices().zip(v.chars().skip(1)).find(|((_, a), b)| a.is_whitespace() && matches!(b, '#' | ';'));
    cut.map_or(v, |((i, _), _)| &v[..i])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn later_lines_win_and_names_ignore_case() {
        let t = "\
root = TRUE
[*]
Indent_Style = Tab
indent_size: 8   ; old comment
; indent_size = 1
[*.py]
indent_style=space
root = false
[*.c
indent_size = 99
[*.py]
indent_size = 4 # four
";
        let mut notes = Vec::new();
        let (root, props) = read(t, "src/a.py", &mut |n| notes.push(n));
        assert!(root);
        let map: BTreeMap<_, _> = props.into_iter().collect();
        assert_eq!((map["indent_style"].as_str(), map["indent_size"].as_str()), ("space", "4"));
        assert_eq!(notes, ["line 9 has a section that never closes"]);
        // `root` counts only above the first section.
        assert!(!read("[*]\nroot = true\n", "a", &mut |_| {}).0);
    }
}

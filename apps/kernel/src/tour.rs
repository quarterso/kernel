//! Understand a new code base (row 9): `kernel-cli overview [--repo FOLDER] [--json]`. One page from the project's own
//! files: the README, the languages, where the program starts, the interrupt handlers, its tasks, the files that change
//! most often and the notes left in the code. It only reads. Entry points are found by their lines, not by compiling.

use std::collections::BTreeMap;

use serde_json::json;

use crate::field;
use crate::overview::Block;

pub const USAGE: &str = "kernel-cli overview [--repo FOLDER] [--json]\n\nExit 0 every source file read, 5 one not read, 2 bad input.";

/// A file above this size is counted and not read.
const MOST: u64 = 4 << 20;
const SHOWN: usize = 15;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn language(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "c" => "C",
        "h" => "C headers",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "C++",
        "ino" => "Arduino",
        "s" | "asm" => "Assembly",
        "ld" | "lds" => "Linker script",
        "rs" => "Rust",
        "py" => "Python",
        "go" => "Go",
        "java" => "Java",
        "js" | "jsx" | "mjs" => "JavaScript",
        "ts" | "tsx" => "TypeScript",
        "v" | "sv" | "vhd" | "vhdl" => "Hardware description",
        "sh" => "Shell",
        _ => return None,
    })
}

/// "int main(void) {" and its like. A prototype, which ends with `;`, and a call are not where a program starts.
fn starts_here(language: &str, line: &str) -> bool {
    let l = line.trim();
    if l.ends_with(';') || l.starts_with("//") || l.starts_with('*') {
        return false;
    }
    match language {
        "C" | "C++" | "Arduino" => {
            let l = l.strip_prefix("extern \"C\" ").unwrap_or(l);
            ["int main(", "int main (", "void main(", "void app_main(", "void setup(", "void setup (", "void loop(", "void loop ("].iter().any(|s| l.starts_with(s))
        }
        "Rust" => l.starts_with("fn main(") || l.starts_with("pub fn main(") || l.starts_with("async fn main("),
        "Python" => l.starts_with("if __name__ =="),
        "Go" => l.starts_with("func main("),
        "Java" => l.contains("static void main("),
        _ => false,
    }
}

/// The name of an interrupt handler that this line defines.
fn handler(line: &str) -> Option<&str> {
    let l = line.trim();
    if l.ends_with(';') || l.starts_with("//") || l.starts_with('*') {
        return None;
    }
    let (head, _) = l.split_once('(')?;
    let (kind, name) = head.trim_end().rsplit_once([' ', '\t'])?;
    (kind.contains("void") && (name.ends_with("_IRQHandler") || name.ends_with("_Handler"))).then_some(name)
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo"], &["json"], USAGE)?;
    o.files(0, USAGE)?;
    let root = std::path::absolute(o.one("repo")?.unwrap_or(".")).map_err(|e| e.to_string())?;
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let files = crate::files::Files::of(&root, None)?;
    let seen = crate::overview::read(&root, files.names());

    // language -> (files, lines)
    let mut languages: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    let (mut entries, mut handlers, mut unread) = (vec![], vec![], vec![]);
    for name in files.names() {
        let Some(kind) = language(name) else { continue };
        let count = languages.entry(kind).or_default();
        count.0 += 1;
        let Some(bytes) = files.read(name, MOST) else {
            unread.push(name.clone());
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for (i, line) in text.lines().enumerate() {
            count.1 += 1;
            if starts_here(kind, line) {
                entries.push(format!("{name}:{}  {}", i + 1, line.trim().trim_end_matches('{').trim_end()));
            }
            if matches!(kind, "C" | "C++") {
                if let Some(h) = handler(line) {
                    handlers.push(format!("{name}:{}  {h}", i + 1));
                }
            }
        }
    }
    let mut languages: Vec<(&str, usize, usize)> = languages.into_iter().map(|(k, (f, l))| (k, f, l)).collect();
    languages.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(b.0)));

    // How often each file changed in the last 200 commits. A history that is there and cannot be read is said.
    let mut changed: BTreeMap<String, usize> = BTreeMap::new();
    let (mut history, mut history_open) = ("no Git history".to_string(), false);
    match quarter_engine::git::reads(&root).text(&["log", "--format=", "--name-only", "--relative", "-z", "-n", "200"]) {
        Ok(text) => {
            for name in text.split('\0').map(|n| n.trim_start_matches('\n')).filter(|n| !n.is_empty()) {
                *changed.entry(name.to_string()).or_default() += 1;
            }
        }
        Err(e) => {
            if root.ancestors().any(|a| a.join(".git").exists()) {
                (history, history_open) = (format!("Not checked: the Git history was not read: {e}"), true);
            }
        }
    }
    let mut changed: Vec<(String, usize)> = changed.into_iter().filter(|(f, _)| root.join(f).is_file()).collect();
    changed.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

    let tasks: Vec<String> = quarter_compat::ProjectSetup::load(&root).tasks.iter().map(|t| format!("{}  {}", t.name, t.command)).collect();
    let readme: Vec<String> = seen.readme.iter().flat_map(|(_, blocks)| blocks.iter()).take(6).map(|b| match b {
        Block::Title(_, t) | Block::Text(t) => t.clone(),
        Block::Item(sign, t) => format!("{sign} {t}"),
        Block::Code(c) => c.clone(),
    }).collect();
    let notes: Vec<String> = seen.notes.iter().map(|n| format!("{}:{}  {}", n.path, n.line, n.text)).collect();
    let code = if unread.is_empty() && !history_open { 0 } else { 5 };
    if o.flag("json") {
        let v = json!({"files": seen.files, "readme": readme, "languages": languages.iter().map(|(k, f, l)| json!({"language": k, "files": f, "lines": l})).collect::<Vec<_>>(), "starts": entries, "interrupts": handlers, "tasks": tasks, "changed_most": changed.iter().take(SHOWN).map(|(f, n)| json!({"file": f, "commits": n})).collect::<Vec<_>>(), "notes": notes, "not_read": unread, "history_not_read": history_open});
        return Ok((format!("{v:#}\n"), code));
    }
    let mut out = format!("{}: {} files\n", field::name_of(&root.to_string_lossy()), seen.files);
    let mut part = |title: &str, rows: &[String], none: &str| {
        out += &format!("\n{title}\n");
        if rows.is_empty() {
            out += &format!("  {none}\n");
        }
        for r in rows.iter().take(SHOWN) {
            out += &format!("  {r}\n");
        }
        if rows.len() > SHOWN {
            out += &format!("  and {} more (--json shows all)\n", rows.len() - SHOWN);
        }
    };
    part("From the README", &readme, "no README in the top folder");
    part("Languages", &languages.iter().map(|(k, f, l)| format!("{k}: {f} files, {l} lines")).collect::<Vec<_>>(), "no source file of a language Kernel counts");
    part("Where it starts", &entries, "no main function found");
    part("Interrupt handlers", &handlers, "none found by name");
    part("Tasks in the project's files", &tasks, "none found");
    part("Changed most often (last 200 commits)", &changed.iter().map(|(f, n)| format!("{f}: {n}")).collect::<Vec<_>>(), &history);
    part("Notes left in the code", &notes, "no TODO, FIXME, HACK or XXX");
    if !unread.is_empty() {
        part("Not checked: these files were not read", &unread, "");
    }
    Ok((out, code))
}

//! Keys for Kernel's commands: three presets, and a person's own VS Code keys.
//!
//! Keys are written as GPUI wants them: `ctrl-shift-k`, two steps as
//! `ctrl-k s`. With shift and a key that is not a letter, GPUI sees the shifted
//! sign and no shift, so Cmd+Shift+] is `cmd-}`.

use serde_json::Value;

use crate::{Os, jsonc};

/// Whose habits the keys follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Preset {
    /// VS Code's keys, with one step where VS Code needs two, and `i` for the
    /// agent as in Cursor.
    #[default]
    Kernel,
    VsCode,
    JetBrains,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub keys: String,
    pub command: String,
    /// Where it holds, as a GPUI context: `editor`, `terminal`, `!terminal`,
    /// or several with `&&`. `None` is everywhere.
    pub when: Option<String>,
}

/// Every command the presets know.
pub const COMMANDS: [&str; 42] = [
    "file.save",
    "file.save-all",
    "file.quick-open",
    "file.close-tab",
    "edit.undo",
    "edit.redo",
    "edit.cut",
    "edit.copy",
    "edit.paste",
    "edit.select-all",
    "edit.find",
    "edit.replace",
    "edit.comment",
    "edit.move-line-up",
    "edit.move-line-down",
    "edit.duplicate-line",
    "edit.delete-line",
    "edit.next-occurrence",
    "edit.go-to-line",
    "edit.go-to-symbol",
    "edit.format",
    "search.files",
    "palette.commands",
    "view.terminal",
    "view.files",
    "view.changes",
    "view.agent",
    "view.problems",
    "task.run",
    "task.build",
    "task.test",
    "tab.next",
    "tab.previous",
    "edit.find-next",
    "edit.find-previous",
    "edit.line-below",
    "edit.line-above",
    "edit.select-line",
    "edit.select-every",
    "edit.matching-bracket",
    "go.back",
    "go.forward",
];

/// Command, keys on a Mac, keys elsewhere. `|` parts several keys for one
/// command, and the first is the one to show.
type Row = (&'static str, &'static str, &'static str);

/// The same in every preset.
const COMMON: [Row; 11] = [
    ("edit.undo", "cmd-z", "ctrl-z"),
    ("edit.cut", "cmd-x", "ctrl-x"),
    ("edit.copy", "cmd-c", "ctrl-c"),
    ("edit.paste", "cmd-v", "ctrl-v"),
    ("edit.select-all", "cmd-a", "ctrl-a"),
    ("edit.find", "cmd-f", "ctrl-f"),
    ("edit.comment", "cmd-/", "ctrl-/"),
    ("search.files", "cmd-shift-f", "ctrl-shift-f"),
    ("view.agent", "cmd-i", "ctrl-i"),
    ("edit.find-next", "cmd-g", "f3"),
    ("edit.find-previous", "cmd-shift-g", "shift-f3"),
];

/// Read from the key tables of VS Code 1.148.
const VSCODE: [Row; 31] = [
    ("file.save", "cmd-s", "ctrl-s"),
    ("file.save-all", "cmd-alt-s", "ctrl-k s"),
    ("file.quick-open", "cmd-p", "ctrl-p"),
    ("file.close-tab", "cmd-w", "ctrl-w|ctrl-f4"),
    ("edit.redo", "cmd-shift-z", "ctrl-y|ctrl-shift-z"),
    ("edit.replace", "cmd-alt-f", "ctrl-h"),
    ("edit.move-line-up", "alt-up", "alt-up"),
    ("edit.move-line-down", "alt-down", "alt-down"),
    ("edit.duplicate-line", "alt-shift-down", "alt-shift-down"),
    ("edit.delete-line", "cmd-shift-k", "ctrl-shift-k"),
    ("edit.next-occurrence", "cmd-d", "ctrl-d"),
    ("edit.go-to-line", "ctrl-g", "ctrl-g"),
    ("edit.go-to-symbol", "cmd-shift-o", "ctrl-shift-o"),
    ("edit.format", "alt-shift-f", "alt-shift-f"),
    ("palette.commands", "cmd-shift-p|f1", "ctrl-shift-p|f1"),
    ("view.terminal", "ctrl-`", "ctrl-`"),
    ("view.files", "cmd-shift-e", "ctrl-shift-e"),
    ("view.changes", "ctrl-shift-g", "ctrl-shift-g"),
    ("view.problems", "cmd-shift-m", "ctrl-shift-m"),
    ("task.run", "ctrl-f5", "ctrl-f5"),
    ("task.build", "cmd-shift-b", "ctrl-shift-b"),
    ("task.test", "cmd-; a", "ctrl-; a"),
    ("tab.next", "cmd-alt-right|cmd-}", "ctrl-pagedown"),
    ("tab.previous", "cmd-alt-left|cmd-{", "ctrl-pageup"),
    ("edit.line-below", "cmd-enter", "ctrl-enter"),
    ("edit.line-above", "cmd-shift-enter", "ctrl-shift-enter"),
    ("edit.select-line", "cmd-l", "ctrl-l"),
    ("edit.select-every", "cmd-shift-l", "ctrl-shift-l"),
    ("edit.matching-bracket", "cmd-|", "ctrl-|"),
    ("go.back", "ctrl--", "alt-left"),
    ("go.forward", "ctrl-_", "alt-right"),
];

/// The default keymaps of the JetBrains IDEs. They have no key for one file's
/// save, because Ctrl+S saves all, none to select the line, and none for an agent.
const JETBRAINS: [Row; 29] = [
    ("file.save-all", "cmd-s", "ctrl-s"),
    ("file.quick-open", "cmd-shift-o", "ctrl-shift-n"),
    ("file.close-tab", "cmd-w", "ctrl-f4"),
    ("edit.redo", "cmd-shift-z", "ctrl-shift-z"),
    ("edit.replace", "cmd-r", "ctrl-r"),
    ("edit.move-line-up", "alt-shift-up", "alt-shift-up"),
    ("edit.move-line-down", "alt-shift-down", "alt-shift-down"),
    ("edit.duplicate-line", "cmd-d", "ctrl-d"),
    ("edit.delete-line", "cmd-backspace", "ctrl-y"),
    ("edit.next-occurrence", "ctrl-g", "alt-j"),
    ("edit.go-to-line", "cmd-l", "ctrl-g"),
    ("edit.go-to-symbol", "cmd-f12", "ctrl-f12"),
    ("edit.format", "cmd-alt-l", "ctrl-alt-l"),
    ("palette.commands", "cmd-shift-a", "ctrl-shift-a"),
    ("view.terminal", "alt-f12", "alt-f12"),
    ("view.files", "cmd-1", "alt-1"),
    ("view.changes", "cmd-0", "alt-0"),
    ("view.problems", "cmd-6", "alt-6"),
    ("task.run", "ctrl-r", "shift-f10"),
    ("task.build", "cmd-f9", "ctrl-f9"),
    ("task.test", "ctrl-shift-r", "ctrl-shift-f10"),
    ("tab.next", "cmd-}", "alt-right"),
    ("tab.previous", "cmd-{", "alt-left"),
    ("edit.line-below", "shift-enter", "shift-enter"),
    ("edit.line-above", "cmd-alt-enter", "ctrl-alt-enter"),
    ("edit.select-every", "ctrl-cmd-g", "ctrl-alt-shift-j"),
    ("edit.matching-bracket", "ctrl-m", "ctrl-shift-m"),
    ("go.back", "cmd-[", "ctrl-alt-left"),
    ("go.forward", "cmd-]", "ctrl-alt-right"),
];

/// Where Kernel's own preset parts from VS Code.
const KERNEL: [Row; 3] = [
    ("file.save-all", "cmd-alt-s", "ctrl-alt-s"),
    ("task.run", "cmd-r", "ctrl-r"),
    ("task.test", "cmd-shift-r", "ctrl-shift-r"),
];

/// On Linux VS Code has other keys for these two, as desktops use the first.
const VSCODE_LINUX: [Row; 2] =
    [("edit.duplicate-line", "", "ctrl-alt-shift-down"), ("edit.format", "", "ctrl-shift-i")];

/// The keys of a row. `|` parts them, but at the end after a `-` it is the key itself: Ctrl+Shift+\ is `ctrl-|`.
fn each_key(keys: &'static str) -> impl Iterator<Item = &'static str> {
    let one = keys.ends_with("-|");
    keys.split(move |c| c == '|' && !one)
}

/// The keys of a preset on this machine.
pub fn bindings(preset: Preset) -> Vec<Binding> {
    bindings_for(preset, Os::current())
}

pub fn bindings_for(preset: Preset, os: Os) -> Vec<Binding> {
    let over: &[&[Row]] = match (preset, os) {
        (Preset::JetBrains, _) => &[&JETBRAINS, &COMMON],
        (Preset::VsCode, Os::Linux) => &[&VSCODE_LINUX, &VSCODE_AGENT, &VSCODE, &COMMON],
        (Preset::VsCode, _) => &[&VSCODE_AGENT, &VSCODE, &COMMON],
        (Preset::Kernel, Os::Linux) => &[&KERNEL, &VSCODE_LINUX, &VSCODE, &COMMON],
        (Preset::Kernel, _) => &[&KERNEL, &VSCODE, &COMMON],
    };
    let mut out = Vec::new();
    for command in COMMANDS {
        let Some((_, mac, other)) = over.iter().flat_map(|t| t.iter()).find(|r| r.0 == command) else { continue };
        let keys = if os == Os::Mac { mac } else { other };
        out.extend(each_key(keys).map(|k| Binding {
            keys: k.into(),
            command: command.into(),
            when: context_of(command),
        }));
    }
    out
}

const VSCODE_AGENT: [Row; 1] = [("view.agent", "ctrl-cmd-i", "ctrl-alt-i")];

/// Line edits hold only in the editor. In a terminal Ctrl+D and Ctrl+R belong
/// to the shell.
fn context_of(command: &str) -> Option<String> {
    const EDITOR: [&str; 13] = [
        "edit.replace",
        "edit.comment",
        "edit.move-line-up",
        "edit.move-line-down",
        "edit.duplicate-line",
        "edit.delete-line",
        "edit.next-occurrence",
        "edit.format",
        "edit.line-below",
        "edit.line-above",
        "edit.select-line",
        "edit.select-every",
        "edit.matching-bracket",
    ];
    EDITOR.contains(&command).then(|| "editor".to_string())
}

/// The first key of a command, for a menu or a tip.
pub fn key_for<'a>(bindings: &'a [Binding], command: &str) -> Option<&'a str> {
    bindings.iter().find(|b| b.command == command).map(|b| b.keys.as_str())
}

/// What a `keybindings.json` came to.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Import {
    /// Keys that now start a Kernel command.
    pub bindings: Vec<Binding>,
    /// Default keys the person switched off (`"command": "-..."`).
    pub removed: Vec<Binding>,
    /// Keys that do nothing in Kernel yet.
    pub not_yet: Vec<NotYet>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotYet {
    /// As the file has them.
    pub keys: String,
    /// VS Code's id.
    pub command: String,
    pub reason: String,
}

impl Import {
    /// The preset with the person's own keys in place of it where both use a
    /// key. Theirs come first, so `key_for` and a menu show them.
    pub fn over(&self, mut preset: Vec<Binding>) -> Vec<Binding> {
        preset.retain(|p| {
            let off = self.removed.iter().any(|r| r.command == p.command && r.keys == p.keys);
            // A key of theirs that holds everywhere also beats one for the editor.
            let taken = self.bindings.iter().any(|b| b.keys == p.keys && (b.when.is_none() || b.when == p.when));
            !off && !taken
        });
        self.bindings.iter().cloned().chain(preset).collect()
    }
}

/// VS Code's ids for Kernel's commands. The last few are those of Cursor and
/// Windsurf.
const IDS: [(&str, &str); 56] = [
    ("workbench.action.files.save", "file.save"),
    ("workbench.action.files.saveAll", "file.save-all"),
    ("saveAll", "file.save-all"),
    ("workbench.action.quickOpen", "file.quick-open"),
    ("workbench.action.closeActiveEditor", "file.close-tab"),
    ("undo", "edit.undo"),
    ("redo", "edit.redo"),
    ("editor.action.clipboardCutAction", "edit.cut"),
    ("editor.action.clipboardCopyAction", "edit.copy"),
    ("editor.action.clipboardPasteAction", "edit.paste"),
    ("editor.action.selectAll", "edit.select-all"),
    ("actions.find", "edit.find"),
    ("editor.action.startFindReplaceAction", "edit.replace"),
    ("editor.action.commentLine", "edit.comment"),
    ("editor.action.moveLinesUpAction", "edit.move-line-up"),
    ("editor.action.moveLinesDownAction", "edit.move-line-down"),
    ("editor.action.copyLinesDownAction", "edit.duplicate-line"),
    ("editor.action.duplicateSelection", "edit.duplicate-line"),
    ("editor.action.deleteLines", "edit.delete-line"),
    ("editor.action.addSelectionToNextFindMatch", "edit.next-occurrence"),
    ("workbench.action.gotoLine", "edit.go-to-line"),
    ("workbench.action.gotoSymbol", "edit.go-to-symbol"),
    ("editor.action.formatDocument", "edit.format"),
    ("workbench.action.findInFiles", "search.files"),
    ("workbench.view.search", "search.files"),
    ("workbench.action.showCommands", "palette.commands"),
    ("workbench.action.terminal.toggleTerminal", "view.terminal"),
    ("workbench.action.terminal.focus", "view.terminal"),
    ("workbench.view.explorer", "view.files"),
    ("workbench.view.scm", "view.changes"),
    ("workbench.action.chat.open", "view.agent"),
    ("workbench.action.chat.toggle", "view.agent"),
    ("workbench.panel.chat.view.copilot.focus", "view.agent"),
    ("workbench.actions.view.problems", "view.problems"),
    ("workbench.action.debug.run", "task.run"),
    ("workbench.action.debug.start", "task.run"),
    ("workbench.action.tasks.build", "task.build"),
    ("workbench.action.tasks.test", "task.test"),
    ("testing.runAll", "task.test"),
    ("workbench.action.nextEditor", "tab.next"),
    ("workbench.action.nextEditorInGroup", "tab.next"),
    ("workbench.action.previousEditor", "tab.previous"),
    ("workbench.action.previousEditorInGroup", "tab.previous"),
    ("editor.action.nextMatchFindAction", "edit.find-next"),
    ("editor.action.previousMatchFindAction", "edit.find-previous"),
    ("editor.action.insertLineAfter", "edit.line-below"),
    ("editor.action.insertLineBefore", "edit.line-above"),
    ("expandLineSelection", "edit.select-line"),
    ("editor.action.selectHighlights", "edit.select-every"),
    ("editor.action.jumpToBracket", "edit.matching-bracket"),
    ("workbench.action.navigateBack", "go.back"),
    ("workbench.action.navigateForward", "go.forward"),
    ("aichat.newchataction", "view.agent"),
    ("composer.startComposerPrompt", "view.agent"),
    ("composerMode.agent", "view.agent"),
    ("windsurf.prioritized.chat.open", "view.agent"),
];

/// The Kernel command for a VS Code command id.
pub fn command_for(vscode_id: &str) -> Option<&'static str> {
    IDS.iter().find(|(id, _)| *id == vscode_id).map(|(_, c)| *c)
}

/// Maps the text of a `keybindings.json`. An entry that cannot be used is in
/// `not_yet` with its reason; only a file that is not a list is an error.
pub fn import_vscode(keybindings_json: &str) -> Result<Import, String> {
    import_vscode_for(keybindings_json, Os::current())
}

pub fn import_vscode_for(keybindings_json: &str, os: Os) -> Result<Import, String> {
    let v = jsonc::parse_jsonc(keybindings_json).map_err(|e| format!("keybindings.json: {e}"))?;
    let list = match &v {
        Value::Null => return Ok(Import::default()),
        Value::Array(l) => l,
        _ => return Err("keybindings.json does not hold a list".into()),
    };
    let mut out = Import::default();
    for e in list {
        let text = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or_default();
        let (keys, id) = (text("key"), text("command"));
        // An empty command only switches a key off.
        let (off, id) = id.strip_prefix('-').map_or((false, id), |id| (true, id));
        let made = keys_from_vscode(keys).and_then(|k| {
            let command = command_for(id).ok_or_else(|| {
                if id.is_empty() {
                    "it names no command".to_string()
                } else {
                    "Kernel has no such command yet".to_string()
                }
            })?;
            let when = if off { None } else { context(text("when"), os)? };
            Ok(Binding { keys: k, command: command.into(), when })
        });
        match made {
            Ok(b) if off => out.removed.push(b),
            Ok(b) => {
                // The last entry for a key wins, as in VS Code.
                out.bindings.retain(|x| x.keys != b.keys || x.when != b.when);
                out.bindings.push(b);
            }
            // A default that Kernel never had needs no switching off.
            Err(_) if off => {}
            Err(reason) => out.not_yet.push(NotYet { keys: keys.into(), command: id.into(), reason }),
        }
    }
    Ok(out)
}

/// A VS Code `when` in Kernel's few words, or why it has none.
fn context(when: &str, os: Os) -> Result<Option<String>, String> {
    let why = || format!("it holds only when {when}, which Kernel cannot tell yet");
    if when.contains("||") {
        return Err(why());
    }
    let mut out: Vec<&str> = Vec::new();
    for part in when.split("&&").map(|p| p.trim().trim_matches(['(', ')']).trim()).filter(|p| !p.is_empty()) {
        let word = match part {
            "editorTextFocus" | "textInputFocus" | "editorFocus" => "editor",
            "terminalFocus" => "terminal",
            "!terminalFocus" => "!terminal",
            // True wherever Kernel would run the command at all.
            "!editorReadonly"
            | "editorHasDocumentFormattingProvider"
            | "!inCompositeEditor"
            | "!notebookEditorFocused"
            | "editorIsOpen"
            | "!isComposing" => continue,
            "isMac" if os == Os::Mac => continue,
            "isWindows" if os == Os::Windows => continue,
            "isLinux" if os == Os::Linux => continue,
            _ => return Err(why()),
        };
        if !out.contains(&word) {
            out.push(word);
        }
    }
    Ok((!out.is_empty()).then(|| out.join(" && ")))
}

/// `ctrl+shift+k` as `ctrl-shift-k`, `cmd+k cmd+s` as `cmd-k cmd-s`.
pub fn keys_from_vscode(keys: &str) -> Result<String, String> {
    let steps: Vec<String> = keys.split_whitespace().map(step).collect::<Result<_, _>>()?;
    if steps.is_empty() {
        return Err("it names no key".into());
    }
    Ok(steps.join(" "))
}

fn step(keys: &str) -> Result<String, String> {
    let lower = keys.to_lowercase();
    let mut rest = lower.as_str();
    // In the order they are written out.
    let mut held = [false; 4];
    // VS Code takes the modifiers off the front, with `+` or `-`.
    'next: loop {
        for (name, i) in [("ctrl", 0), ("cmd", 1), ("meta", 1), ("win", 1), ("alt", 2), ("shift", 3)] {
            if let Some(r) = rest.strip_prefix(name).and_then(|r| r.strip_prefix(['+', '-'])) {
                held[i] = true;
                rest = r;
                continue 'next;
            }
        }
        break;
    }
    let mut key = key_name(rest).ok_or_else(|| {
        if rest.is_empty() {
            format!("the key \"{keys}\" has no last part")
        } else {
            format!("Kernel does not know the key \"{rest}\"")
        }
    })?;
    if held[3]
        && let Some(up) = shifted(&key)
    {
        key = up.to_string();
        held[3] = false;
    }
    let mut out = String::new();
    for (on, name) in held.iter().zip(["ctrl-", "cmd-", "alt-", "shift-"]) {
        if *on {
            out.push_str(name);
        }
    }
    Ok(out + &key)
}

/// The sign that shift makes on a US keyboard, where it is another key to GPUI.
fn shifted(key: &str) -> Option<char> {
    const PLAIN: &str = r"`1234567890-=[]\;',./";
    const UP: &str = "~!@#$%^&*()_+{}|:\"<>?";
    let mut c = key.chars();
    let (one, None) = (c.next()?, c.next()) else { return None };
    PLAIN.chars().position(|p| p == one).and_then(|i| UP.chars().nth(i))
}

fn key_name(k: &str) -> Option<String> {
    const SAME: [&str; 14] = [
        "up",
        "down",
        "left",
        "right",
        "pageup",
        "pagedown",
        "home",
        "end",
        "enter",
        "tab",
        "space",
        "backspace",
        "delete",
        "insert",
    ];
    let mut chars = k.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return (!c.is_control() && !c.is_whitespace()).then(|| k.to_string());
    }
    if SAME.contains(&k)
        || k.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n))
    {
        return Some(k.to_string());
    }
    // `[KeyA]` names the place on the keyboard, here read as a US one.
    if let Some(code) = k.strip_prefix('[').and_then(|k| k.strip_suffix(']')) {
        let sign = match code {
            "backquote" => "`",
            "minus" => "-",
            "equal" => "=",
            "bracketleft" => "[",
            "bracketright" => "]",
            "backslash" => "\\",
            "semicolon" => ";",
            "quote" => "'",
            "comma" => ",",
            "period" => ".",
            "slash" => "/",
            "arrowup" => "up",
            "arrowdown" => "down",
            "arrowleft" => "left",
            "arrowright" => "right",
            _ => {
                let one = code.strip_prefix("key").or(code.strip_prefix("digit")).filter(|c| c.len() == 1);
                return one.map(str::to_string).or_else(|| if code.contains('[') { None } else { key_name(code) });
            }
        };
        return Some(sign.to_string());
    }
    Some(
        match k {
            "escape" | "esc" => "escape",
            "numpad_add" => "+",
            "numpad_subtract" => "-",
            "numpad_multiply" => "*",
            "numpad_divide" => "/",
            "numpad_decimal" => ".",
            _ => {
                return k
                    .strip_prefix("numpad")
                    .filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit())
                    .map(str::to_string);
            }
        }
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [(Preset, Os); 9] = {
        use {Os::*, Preset::*};
        [
            (Kernel, Mac),
            (Kernel, Windows),
            (Kernel, Linux),
            (VsCode, Mac),
            (VsCode, Windows),
            (VsCode, Linux),
            (JetBrains, Mac),
            (JetBrains, Windows),
            (JetBrains, Linux),
        ]
    };

    #[test]
    fn presets_are_whole_and_have_no_clashes() {
        for (preset, os) in ALL {
            let b = bindings_for(preset, os);
            let without: Vec<&str> = COMMANDS.into_iter().filter(|c| key_for(&b, c).is_none()).collect();
            let want: &[&str] = if preset == Preset::JetBrains { &["file.save", "edit.select-line"] } else { &[] };
            assert_eq!(without, want, "{preset:?} {os:?}");
            for (i, x) in b.iter().enumerate() {
                // Written in the one form GPUI compares with.
                assert_eq!(
                    keys_from_vscode(&x.keys.replace("cmd-}", "cmd-shift-]").replace("cmd-{", "cmd-shift-[").replace("-|", "-shift-\\").replace("ctrl-_", "ctrl-shift--")).unwrap(),
                    x.keys
                );
                for y in &b[i + 1..] {
                    assert_ne!(x.keys, y.keys, "{} and {} in {preset:?} {os:?}", x.command, y.command);
                    // `ctrl-k` alone would keep `ctrl-k s` from ever being heard.
                    let first = |a: &str, b: &str| b.split_once(' ').is_some_and(|(f, _)| f == a);
                    assert!(!first(&x.keys, &y.keys) && !first(&y.keys, &x.keys));
                }
            }
        }
    }

    #[test]
    fn keys() {
        for (from, to) in [
            ("ctrl+shift+k", "ctrl-shift-k"),
            ("shift+Cmd+P", "cmd-shift-p"),
            ("cmd+k cmd+s", "cmd-k cmd-s"),
            ("cmd+shift+]", "cmd-}"),
            ("ctrl+shift+1", "ctrl-!"),
            ("ctrl+-", "ctrl--"),
            ("ctrl++", "ctrl-+"),
            ("alt+[Slash]", "alt-/"),
            ("shift+[KeyB]", "shift-b"),
            ("win+numpad3", "cmd-3"),
            ("shift+f10", "shift-f10"),
            ("ctrl+é", "ctrl-é"),
        ] {
            assert_eq!(keys_from_vscode(from).as_deref(), Ok(to), "{from}");
        }
        for bad in ["", "ctrl+", "ctrl+hyper", "f25", "[", "[[[]", "[]", "numpad"] {
            assert_eq!(keys_from_vscode(bad).is_ok(), bad == "[", "{bad}");
        }
    }
}

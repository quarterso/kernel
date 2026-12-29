//! Connecting Claude Code: the two hooks that make a checkpoint before an agent works and after each turn.
//! The text is added to a project's `.claude/settings.local.json`, and everything already there stays.

use serde_json::{json, Map, Value};

/// How the hook names the engine. A path with a space is quoted; Claude Code runs hooks in a shell that
/// reads forward slashes on every platform.
fn hook_command(engine: &str, rest: &str) -> String {
    let e = if cfg!(windows) { engine.replace('\\', "/") } else { engine.to_string() };
    if e.chars().all(|c| c.is_ascii_alphanumeric() || "/._-:".contains(c)) {
        format!("{e} {rest}")
    } else if cfg!(windows) {
        format!("\"{e}\" {rest}")
    } else {
        // In single quotes the shell takes every sign as it is: `$`, a backquote and `"` too (test plan F2).
        format!("'{}' {rest}", e.replace('\'', "'\\''"))
    }
}

const START: &str = "undo start --hook";
const MARK: &str = "undo mark --hook --if-changed --review";

/// Whether a hook's `command` runs the engine with these words. A hook that only says the words, such as
/// `echo undo mark`, is not the engine's hook (test plan F1).
fn has_command(v: &Value, part: &str) -> bool {
    match v {
        Value::Array(a) => a.iter().any(|x| has_command(x, part)),
        Value::Object(o) => o.iter().any(|(k, x)| if k == "command" { x.as_str().is_some_and(|c| runs(c, part)) } else { has_command(x, part) }),
        _ => false,
    }
}

/// A command line whose program is the engine, `quarter`, and whose words after it begin with `part`.
fn runs(command: &str, part: &str) -> bool {
    let c = command.trim_start();
    let (program, rest) = match c.chars().next() {
        Some(q @ ('"' | '\'')) => match c[1..].find(q) {
            Some(end) => (&c[1..1 + end], &c[2 + end..]),
            None => return false,
        },
        _ => c.split_once(char::is_whitespace).unwrap_or((c, "")),
    };
    let stem = std::path::Path::new(program).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    stem == "quarter" && rest.trim_start().starts_with(part)
}

/// Are both hooks in this settings file already?
pub fn is_connected(settings: &str) -> bool {
    let Ok(v) = serde_json::from_str::<Value>(settings) else { return false };
    let hooks = v.get("hooks").cloned().unwrap_or(Value::Null);
    has_command(&hooks, START) && has_command(&hooks, "undo mark --hook")
}

/// The settings file with both hooks in it. `existing` is the file now, if there is one.
/// A file that is not a JSON object is refused, never replaced.
pub fn with_hooks(existing: Option<&str>, engine: &str) -> Result<String, String> {
    let mut root: Map<String, Value> = match existing.filter(|t| !t.trim().is_empty()) {
        None => Map::new(),
        Some(t) => match serde_json::from_str(t) {
            Ok(Value::Object(o)) => o,
            Ok(_) => return Err("the settings file is not a JSON object".into()),
            Err(e) => return Err(format!("the settings file is not valid JSON: {e}")),
        },
    };
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    let Value::Object(hooks) = hooks else { return Err("\"hooks\" in the settings file is not an object".into()) };
    for (event, rest) in [("SessionStart", START), ("Stop", MARK)] {
        let list = hooks.entry(event).or_insert_with(|| json!([]));
        let Value::Array(list) = list else { return Err(format!("\"hooks.{event}\" in the settings file is not a list")) };
        let marker = rest.split(" --hook").next().unwrap_or(rest);
        if !list.iter().any(|x| has_command(x, marker)) {
            list.push(json!({"hooks": [{"type": "command", "command": hook_command(engine, rest)}]}));
        }
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(root)).map_err(|e| e.to_string())?;
    text.push('\n');
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_file_gets_both_hooks() {
        let t = with_hooks(None, "/opt/kernel/engine/quarter").unwrap();
        assert!(is_connected(&t));
        assert!(t.contains("\"/opt/kernel/engine/quarter undo start --hook\""));
    }

    #[test]
    fn what_was_there_stays_in_order_and_twice_changes_nothing() {
        let old = r#"{"zeta": 1, "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "say done"}]}]}, "alpha": [2]}"#;
        let t = with_hooks(Some(old), "quarter").unwrap();
        assert!(t.contains("say done") && is_connected(&t));
        assert!(t.find("zeta").unwrap() < t.find("hooks").unwrap() && t.find("hooks").unwrap() < t.find("alpha").unwrap());
        assert_eq!(with_hooks(Some(&t), "quarter").unwrap(), t);
    }

    #[test]
    fn a_broken_file_is_refused() {
        for bad in ["{", "[]", r#"{"hooks": 3}"#, r#"{"hooks": {"Stop": {}}}"#] {
            assert!(with_hooks(Some(bad), "quarter").is_err(), "{bad}");
        }
        assert!(!is_connected("{}"));
    }

    #[test]
    #[cfg(unix)]
    fn a_path_with_a_space_is_quoted() {
        assert_eq!(hook_command("/My Apps/quarter", "x"), "'/My Apps/quarter' x");
    }

    /// Test plan F1 and F2.
    #[test]
    #[cfg(unix)]
    fn a_hook_that_only_says_the_words_does_not_count_and_odd_paths_run_as_they_are() {
        let echo = r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "echo undo start --hook"}]}], "Stop": [{"hooks": [{"type": "command", "command": "echo undo mark --hook"}]}]}}"#;
        assert!(!is_connected(echo));
        let t = with_hooks(Some(echo), "/opt/q/quarter").unwrap();
        assert!(is_connected(&t) && t.contains("/opt/q/quarter undo mark --hook"), "{t}");
        for odd in ["/My $HOME/quarter", "/a \"b\"/quarter", "/it's/quarter"] {
            let c = hook_command(odd, "undo start --hook");
            let out = std::process::Command::new("sh").arg("-c").arg(format!("set -- {c}; printf %s \"$1\"")).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), odd, "{c}");
            assert!(runs(&c, "undo start --hook") || odd.contains('\''), "{c}");
        }
    }
}

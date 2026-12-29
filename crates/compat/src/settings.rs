//! The editor settings for one file, from every place that has a say.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    CrLf,
    Cr,
}

/// `None` means nobody said, so the app's own default holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EditorSettings {
    pub tab_size: Option<usize>,
    pub insert_spaces: Option<bool>,
    pub trim_trailing: Option<bool>,
    pub final_newline: Option<bool>,
    pub eol: Option<Eol>,
    pub rulers: Vec<usize>,
    pub format_on_save: Option<bool>,
    pub word_wrap: Option<bool>,
    /// The first font asked for.
    pub font_family: Option<String>,
    /// The fonts to try after it, in order.
    pub font_fallbacks: Vec<String>,
    pub font_size: Option<f32>,
    /// False when the indent is settled and must not be guessed from the file.
    /// VS Code guesses by default, and `.editorconfig` stops it.
    pub detect_indentation: Option<bool>,
}

/// What VS Code itself sets per language. Read from the built-in extensions of
/// VS Code 1.148. These beat a plain user setting, as they do there.
fn builtin(language: &str) -> Value {
    use serde_json::json;
    match language {
        "go" | "makefile" => json!({"editor.insertSpaces": false}),
        "yaml" | "dockercompose" => json!({"editor.insertSpaces": true, "editor.tabSize": 2}),
        "markdown" => json!({"editor.wordWrap": "on"}),
        "shellscript" => json!({"files.eol": "\n"}),
        "git-commit" => json!({"editor.wordWrap": "off", "editor.rulers": [50, 72]}),
        _ => Value::Null,
    }
}

/// A value by its dotted name. VS Code also takes `{"editor": {"tabSize": 2}}`.
pub fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    if let Some(x) = v.get(key) {
        return Some(x);
    }
    key.match_indices('.')
        .find_map(|(i, _)| v.get(&key[..i]).filter(|x| x.is_object()).and_then(|x| get(x, &key[i + 1..])))
}

pub fn get_str(v: &Value, key: &str) -> Option<String> {
    get(v, key)?.as_str().map(str::to_string)
}

/// The `[rust]` and `[javascript][typescript]` blocks that name this language.
fn blocks<'a>(v: &'a Value, language: &str) -> Vec<&'a Value> {
    let tag = format!("[{language}]");
    let all = v.as_object().into_iter().flatten();
    all.filter(|(k, v)| k.starts_with('[') && k.contains(&tag) && v.is_object()).map(|(_, v)| v).collect()
}

/// `layers` go from the weakest (the user) to the strongest (the folder).
pub fn from_vscode(layers: &[&Value], language: &str) -> EditorSettings {
    let builtin = builtin(language);
    // A language block beats a plain value even from a stronger place. That is
    // VS Code's rule: the layers merge first and the language goes on top.
    let mut order: Vec<&Value> = layers.to_vec();
    order.push(&builtin);
    order.extend(layers.iter().flat_map(|v| blocks(v, language)));

    let mut s = EditorSettings::default();
    for v in order {
        let flag = |k: &str| get(v, k).and_then(Value::as_bool);
        // A wrong kind of value is passed over, as VS Code does.
        set(&mut s.tab_size, get(v, "editor.tabSize").and_then(whole).filter(|n| (1..=100).contains(n)));
        set(&mut s.insert_spaces, flag("editor.insertSpaces"));
        set(&mut s.detect_indentation, flag("editor.detectIndentation"));
        set(&mut s.trim_trailing, flag("files.trimTrailingWhitespace"));
        set(&mut s.final_newline, flag("files.insertFinalNewline"));
        set(&mut s.format_on_save, flag("editor.formatOnSave"));
        set(&mut s.word_wrap, get(v, "editor.wordWrap").and_then(Value::as_str).map(|w| w != "off"));
        match get(v, "files.eol").and_then(Value::as_str) {
            Some("\n") => s.eol = Some(Eol::Lf),
            Some("\r\n") => s.eol = Some(Eol::CrLf),
            Some("auto") => s.eol = None,
            _ => {}
        }
        if let Some(r) = get(v, "editor.rulers").and_then(Value::as_array) {
            s.rulers = r.iter().filter_map(|x| whole(x.get("column").unwrap_or(x))).collect();
        }
        if let Some(f) = get(v, "editor.fontFamily").and_then(Value::as_str) {
            let mut fonts = fonts(f).into_iter();
            s.font_family = fonts.next();
            s.font_fallbacks = fonts.collect();
        }
        set(
            &mut s.font_size,
            get(v, "editor.fontSize").and_then(Value::as_f64).filter(|n| (1.0..=1000.0).contains(n)).map(|n| n as f32),
        );
    }
    s
}

fn set<T>(to: &mut Option<T>, v: Option<T>) {
    if v.is_some() {
        *to = v;
    }
}

/// A whole number, also when it is written `4.0`.
fn whole(v: &Value) -> Option<usize> {
    v.as_u64()
        .or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && (0.0..1e9).contains(f)).map(|f| f as u64))
        .map(|n| n as usize)
}

/// `"Fira Code", 'Courier New', monospace` as a list of names.
pub fn fonts(list: &str) -> Vec<String> {
    list.split(',').map(|f| f.trim().trim_matches(['"', '\'']).trim().to_string()).filter(|f| !f.is_empty()).collect()
}

/// `.editorconfig` has the last word.
pub fn apply_editorconfig(s: &mut EditorSettings, p: &BTreeMap<String, String>) {
    let text = |k: &str| p.get(k).map(String::as_str);
    let number = |k: &str| text(k).and_then(|v| v.parse::<usize>().ok()).filter(|n| (1..=100).contains(n));
    let flag = |k: &str| match text(k) {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    };
    let tabs = match text("indent_style") {
        Some("tab") => Some(true),
        Some("space") => Some(false),
        _ => None,
    };
    let (indent, tab) = (number("indent_size"), number("tab_width"));
    // With tabs the width of a tab is what shows. Each stands in for the other.
    let size = if tabs == Some(true) { tab.or(indent) } else { indent.or(tab) };
    if tabs.is_some() || size.is_some() {
        s.detect_indentation = Some(false);
    }
    set(&mut s.insert_spaces, tabs.map(|t| !t));
    set(&mut s.tab_size, size);
    set(&mut s.trim_trailing, flag("trim_trailing_whitespace"));
    set(&mut s.final_newline, flag("insert_final_newline"));
    match text("end_of_line") {
        Some("lf") => s.eol = Some(Eol::Lf),
        Some("crlf") => s.eol = Some(Eol::CrLf),
        Some("cr") => s.eol = Some(Eol::Cr),
        _ => {}
    }
    if let Some(n) = text("max_line_length").and_then(|v| v.parse::<usize>().ok()).filter(|n| (1..=10_000).contains(n))
    {
        s.rulers = vec![n];
    }
}

/// `files.exclude` or `search.exclude`, all layers merged. The defaults are
/// those of VS Code 1.148; `false` in a settings file takes one back.
pub fn excludes(layers: &[&Value], key: &str, notes: &mut Vec<String>) -> Vec<String> {
    let defaults: &[&str] = match key {
        "files.exclude" => &["**/.git", "**/.svn", "**/.hg", "**/.DS_Store", "**/Thumbs.db"],
        _ => &["**/node_modules", "**/bower_components", "**/*.code-search"],
    };
    let mut all: Map<String, Value> = defaults.iter().map(|d| (d.to_string(), Value::Bool(true))).collect();
    for o in layers.iter().filter_map(|v| get(v, key)).filter_map(Value::as_object) {
        all.extend(o.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    let mut out = Vec::new();
    for (k, v) in all {
        match v {
            Value::Bool(true) => out.push(k),
            Value::Object(_) => notes.push(format!(
                "{key}: \"{k}\" hides a file only when another one is beside it. Kernel shows such files."
            )),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn language_blocks_beat_stronger_plain_values() {
        let user = json!({"editor.tabSize": 8, "[python]": {"editor.tabSize": 3}});
        let folder = json!({"editor.tabSize": 2, "[javascript][typescript]": {"editor.formatOnSave": true}});
        assert_eq!(from_vscode(&[&user, &folder], "rust").tab_size, Some(2));
        assert_eq!(from_vscode(&[&user, &folder], "python").tab_size, Some(3));
        assert_eq!(from_vscode(&[&user, &folder], "typescript").format_on_save, Some(true));
        assert_eq!(from_vscode(&[&user, &folder], "script").format_on_save, None);
    }

    #[test]
    fn a_makefile_keeps_its_tabs() {
        let user = json!({"editor.insertSpaces": true, "editor.tabSize": 4});
        let s = from_vscode(&[&user], "makefile");
        assert_eq!((s.insert_spaces, s.tab_size), (Some(false), Some(4)));
        let own = json!({"[makefile]": {"editor.insertSpaces": true}});
        assert_eq!(from_vscode(&[&own], "makefile").insert_spaces, Some(true));
    }

    #[test]
    fn values_of_the_wrong_kind_are_passed_over() {
        let v = json!({
            "editor": {"tabSize": 2}, "editor.fontSize": 13.5, "editor.rulers": [80, {"column": 120, "color": "#fff"}, "x"],
            "editor.fontFamily": "'Fira Code', \"Courier New\", monospace", "files.eol": "\r\n", "editor.wordWrap": "bounded"
        });
        let s = from_vscode(
            &[
                &v,
                &json!({"editor.tabSize": "auto", "editor.fontSize": -1, "editor.insertSpaces": 1}),
                &Value::Null,
                &json!([1]),
            ],
            "c",
        );
        let want = EditorSettings {
            tab_size: Some(2),
            eol: Some(Eol::CrLf),
            rulers: vec![80, 120],
            word_wrap: Some(true),
            font_family: Some("Fira Code".into()),
            font_fallbacks: vec!["Courier New".into(), "monospace".into()],
            font_size: Some(13.5),
            ..Default::default()
        };
        assert_eq!(s, want);
    }

    #[test]
    fn editorconfig_indent_rules() {
        let with = |pairs: &[(&str, &str)]| {
            let mut s = EditorSettings { tab_size: Some(7), ..Default::default() };
            apply_editorconfig(&mut s, &pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect());
            (s.insert_spaces, s.tab_size, s.detect_indentation)
        };
        assert_eq!(with(&[("indent_style", "space"), ("indent_size", "2")]), (Some(true), Some(2), Some(false)));
        assert_eq!(
            with(&[("indent_style", "tab"), ("indent_size", "4"), ("tab_width", "8")]),
            (Some(false), Some(8), Some(false))
        );
        assert_eq!(
            with(&[("indent_style", "space"), ("indent_size", "tab"), ("tab_width", "3")]),
            (Some(true), Some(3), Some(false))
        );
        assert_eq!(with(&[("indent_style", "tab")]), (Some(false), Some(7), Some(false)));
        assert_eq!(with(&[("indent_size", "-1"), ("tab_width", "0")]), (None, Some(7), None));
    }

    #[test]
    fn excludes_merge_and_can_be_taken_back() {
        let user = json!({"files.exclude": {"**/*.pyc": true, "**/.git": false}});
        let folder = json!({"files.exclude": {"**/*.pyc": false, "out": true, "**/*.js": {"when": "$(basename).ts"}}});
        let mut notes = Vec::new();
        assert_eq!(
            excludes(&[&user, &folder], "files.exclude", &mut notes),
            ["**/.svn", "**/.hg", "**/.DS_Store", "**/Thumbs.db", "out"]
        );
        assert_eq!(notes.len(), 1);
    }
}

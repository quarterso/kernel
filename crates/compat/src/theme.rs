//! VS Code colour themes as a plain list of colours.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{io, jsonc};

/// Red, green, blue and alpha, each 0 to 255.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    /// `0xRRGGBB` with full alpha.
    pub const fn rgb(v: u32) -> Color {
        Color { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8, a: 255 }
    }

    /// `#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA`. Themes in the wild also have
    /// `#RRGGBB;`, spaces and no `#`.
    pub fn parse(s: &str) -> Option<Color> {
        let s = s.trim().trim_end_matches(';').trim_end();
        let hex = s.strip_prefix('#').unwrap_or(s);
        let n: Vec<u8> = hex.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
        let two = |i: usize| n[i] * 16 + n[i + 1];
        let one = |i: usize| n[i] * 17;
        Some(match n.len() {
            3 => Color { r: one(0), g: one(1), b: one(2), a: 255 },
            4 => Color { r: one(0), g: one(1), b: one(2), a: one(3) },
            6 => Color { r: two(0), g: two(2), b: two(4), a: 255 },
            8 => Color { r: two(0), g: two(2), b: two(4), a: two(6) },
            _ => return None,
        })
    }

    /// `0xRRGGBBAA`, as `gpui::rgba` takes it.
    pub fn to_u32(self) -> u32 {
        u32::from_be_bytes([self.r, self.g, self.b, self.a])
    }

    /// The colour as it looks on an opaque `under`.
    pub fn over(self, under: Color) -> Color {
        let mix = |t: u8, u: u8| ((t as u32 * self.a as u32 + u as u32 * (255 - self.a as u32) + 127) / 255) as u8;
        Color { r: mix(self.r, under.r), g: mix(self.g, under.g), b: mix(self.b, under.b), a: 255 }
    }

    /// The usual weights of the eye, 0 to 255.
    fn light(self) -> u32 {
        (self.r as u32 * 299 + self.g as u32 * 587 + self.b as u32 * 114) / 1000
    }
}

/// A theme's colours. Those it leaves out are VS Code's own defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeColors {
    pub name: Option<String>,
    pub dark: bool,
    pub background: Color,
    pub foreground: Color,
    pub selection: Color,
    /// The line the cursor is in. Clear when the theme marks it with a border.
    pub line_highlight: Color,
    pub cursor: Color,
    pub gutter: Color,
    pub line_number: Color,
    /// The terminal and problems panel.
    pub panel: Color,
    pub side_bar: Color,
    pub border: Color,
    pub keyword: Color,
    pub function: Color,
    pub type_name: Color,
    pub string: Color,
    pub number: Color,
    pub comment: Color,
    pub constant: Color,
    pub variable: Color,
    pub property: Color,
    pub operator: Color,
    pub punctuation: Color,
    pub attribute: Color,
    pub tag: Color,
    /// What was passed over and why.
    pub notes: Vec<String>,
}

/// How many `include` steps to follow. Real themes have one or two.
const MAX_INCLUDES: usize = 10;

/// Loads a theme file and the files it includes.
pub fn load(path: &Path) -> Result<ThemeColors, String> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut next = Some(io::normalize(path));
    let mut files = Vec::new();
    while let Some(p) = next.take() {
        if seen.contains(&p) {
            return Err(format!("{} includes itself", p.display()));
        }
        if files.len() > MAX_INCLUDES {
            return Err(format!("{} includes more than {MAX_INCLUDES} files in a row", path.display()));
        }
        let text = io::read_text(&p)?.ok_or_else(|| match seen.last() {
            Some(by) => format!("{} includes {}, which does not exist", by.display(), p.display()),
            None => format!("{} does not exist", p.display()),
        })?;
        let v = jsonc::parse_jsonc(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        next = v.get("include").and_then(Value::as_str).map(|i| io::join(p.parent().unwrap_or(Path::new("")), i));
        seen.push(p);
        files.push(v);
    }
    from_layers(&files)
}

/// The colours of one theme text. An `include` is named in the notes; use
/// `load` to follow it.
pub fn parse(text: &str) -> Result<ThemeColors, String> {
    let v = jsonc::parse_jsonc(text)?;
    let mut t = from_layers(std::slice::from_ref(&v))?;
    if let Some(i) = v.get("include").and_then(Value::as_str) {
        t.notes.push(format!("It builds on {i}, which was not read."));
    }
    Ok(t)
}

/// One scope selector and its colour.
struct Rule {
    /// The last part of the selector, such as `entity.name.function`.
    scope: String,
    color: Color,
}

/// `files` starts with the theme itself; the files it includes follow.
fn from_layers(files: &[Value]) -> Result<ThemeColors, String> {
    if !files.iter().any(|f| {
        f.get("colors").is_some_and(Value::is_object)
            || f.get("tokenColors").is_some()
            || f.get("settings").is_some_and(Value::is_array)
    }) {
        return Err("it has no \"colors\" and no \"tokenColors\", so it is not a colour theme".into());
    }
    let mut notes = Vec::new();
    let mut color = |key: &str| {
        files.iter().find_map(|f| {
            let v = f.get("colors")?.get(key)?;
            let c = v.as_str().and_then(Color::parse);
            if c.is_none() && !v.is_null() {
                notes.push(format!("{key} is {v}, which is not a colour."));
            }
            c
        })
    };
    let named = |k: &str| files.iter().find_map(|f| f.get(k)?.as_str());
    // The entry without a scope is the old way to say these two.
    let mut rules: Vec<Rule> = Vec::new();
    let (mut base_fg, mut base_bg) = (None, None);
    let mut skipped = None;
    for f in files.iter().rev() {
        let list = match f.get("tokenColors").or(f.get("settings")) {
            Some(Value::Array(l)) => l,
            Some(Value::String(file)) => {
                skipped = Some(format!("Its token colours are in {file}, a kind of file Kernel does not read."));
                continue;
            }
            _ => continue,
        };
        for r in list {
            let get = |k: &str| r.get("settings").and_then(|s| s.get(k)).and_then(Value::as_str).and_then(Color::parse);
            let scopes: Vec<&str> = match r.get("scope") {
                Some(Value::String(s)) => s.split(',').collect(),
                Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).flat_map(|s| s.split(',')).collect(),
                _ => {
                    base_fg = get("foreground").or(base_fg);
                    base_bg = get("background").or(base_bg);
                    continue;
                }
            };
            let Some(color) = get("foreground") else { continue };
            for s in scopes {
                // `string - string.regexp` is a string for our purpose. A scope
                // that needs a parent (`source.css entity.name.tag`) speaks of
                // one language only, so it does not colour the whole group.
                let s = s.split(" -").next().unwrap_or_default().trim();
                if !s.is_empty() && !s.contains(char::is_whitespace) {
                    rules.push(Rule { scope: s.to_string(), color });
                }
            }
        }
    }

    let background = color("editor.background").or(base_bg);
    let dark = match named("type") {
        Some("light" | "hcLight" | "vs") => false,
        Some("dark" | "hc" | "hcDark" | "vs-dark" | "hc-black") => true,
        // The extension says it, not the file. The background tells as well,
        // and a theme that leaves even that to the defaults has it in its name.
        _ => {
            background.map_or(!named("name").unwrap_or_default().to_lowercase().contains("light"), |b| b.light() < 128)
        }
    };
    // The defaults are those of VS Code 1.148, dark then light.
    let or = |c: Option<Color>, d: u32, l: u32| c.unwrap_or(Color::rgb(if dark { d } else { l }));
    let background = or(background, 0x1E1E1E, 0xFFFFFF);
    let foreground = or(color("editor.foreground").or(base_fg).or(color("foreground")), 0xBBBBBB, 0x333333);
    const CLEAR: Color = Color { r: 0, g: 0, b: 0, a: 0 };
    let token = |scopes: &[&str]| scopes.iter().find_map(|s| best(&rules, s)).unwrap_or(foreground);
    let mut t = ThemeColors {
        name: named("name").map(str::to_string),
        dark,
        background,
        foreground,
        selection: or(color("editor.selectionBackground"), 0x264F78, 0xADD6FF),
        line_highlight: color("editor.lineHighlightBackground").unwrap_or(CLEAR),
        cursor: or(color("editorCursor.foreground"), 0xAEAFAD, 0x000000),
        gutter: color("editorGutter.background").unwrap_or(background),
        line_number: or(color("editorLineNumber.foreground"), 0x858585, 0x237893),
        panel: color("panel.background").unwrap_or(background),
        side_bar: or(color("sideBar.background"), 0x252526, 0xF3F3F3),
        border: color("panel.border")
            .or(color("editorGroup.border"))
            .or(color("sideBar.border"))
            .or(color("contrastBorder"))
            .unwrap_or(Color { r: 0x80, g: 0x80, b: 0x80, a: 89 }),
        keyword: token(&["keyword.control.flow", "storage.type.function", "storage.modifier"]),
        function: token(&["entity.name.function.call", "support.function.builtin"]),
        type_name: token(&[
            "entity.name.type.class",
            "support.type.primitive",
            "support.class",
            "storage.type.primitive",
        ]),
        string: token(&["string.quoted.double"]),
        number: token(&["constant.numeric.decimal"]),
        comment: token(&["comment.line.double-slash"]),
        constant: token(&["constant.language.boolean", "variable.other.constant"]),
        variable: token(&["variable.other.readwrite"]),
        property: token(&[
            "variable.other.property",
            "variable.other.object.property",
            "support.type.property-name",
            "meta.object-literal.key",
        ]),
        operator: token(&["keyword.operator.arithmetic"]),
        punctuation: token(&["punctuation.separator.comma", "punctuation.terminator.statement", "meta.brace.round"]),
        attribute: token(&["entity.other.attribute-name.html"]),
        tag: token(&["entity.name.tag.html"]),
        notes: Vec::new(),
    };
    notes.extend(skipped);
    if rules.is_empty() {
        notes.push("It has no token colours, so all code has one colour.".into());
    }
    t.notes = notes;
    Ok(t)
}

/// The TextMate rule: the longest selector that covers the scope wins, and of
/// two equals the later one.
fn best(rules: &[Rule], scope: &str) -> Option<Color> {
    let covers =
        |r: &&Rule| scope.strip_prefix(r.scope.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
    rules.iter().filter(covers).max_by_key(|r| r.scope.len()).map(|r| r.color)
}

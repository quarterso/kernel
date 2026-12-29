//! A person's own setup, keys and theme.

mod common;

use common::Dir;
use quarter_compat::keymap::{self, Binding, Preset};
use quarter_compat::theme::{self, Color};
use quarter_compat::{Os, UserApp, UserSetup};

#[test]
fn vscode_setup() {
    let d = Dir::new(&[
        (
            "Cursor/User/settings.json",
            "{ // mine\n \"workbench.colorTheme\": \"Ayu Dark\", \"editor.fontFamily\": \"'JetBrains Mono', monospace\", \"editor.fontSize\": 13, }",
        ),
        ("Cursor/User/keybindings.json", "[{\"key\": \"cmd+s\", \"command\": \"saveAll\"}]"),
        (
            "Cursor/User/globalStorage/storage.json",
            r#"{"lastKnownMenubarData": {"menus": {"File": {"items": [{"id": "x"}, {"submenu": {"items": [
            {"id": "openRecentFolder", "uri": {"path": "/home/ada/from menu", "scheme": "file"}}, {"id": "openRecentFolder", "uri": {"path": "/r", "scheme": "vscode-remote"}}]}}]}}}}"#,
        ),
    ]);
    d.write("Cursor/User/globalStorage/state.vscdb", include_bytes!("data/state.vscdb"));
    let u = UserSetup::load(&d.0.join("Cursor/User")).unwrap();
    assert_eq!(
        (u.app, u.name.as_str(), u.theme.as_deref(), u.font_family.as_deref(), u.font_size),
        (UserApp::Cursor, "Cursor", Some("Ayu Dark"), Some("JetBrains Mono"), Some(13.0))
    );
    let recent: Vec<String> = u.recent.iter().map(|p| p.to_string_lossy().into_owned()).collect();
    assert_eq!(recent, ["/home/ada/all.code-workspace", "/home/ada/my amp", "/home/ada/old", "/home/ada/from menu"]);
    assert_eq!((u.preset(), u.own_keys().unwrap().unwrap().bindings.len(), u.notes.len()), (Preset::VsCode, 1, 0));
    assert!(u.last_used.is_some());
}

#[test]
fn a_broken_setup_still_loads() {
    let d = Dir::new(&[("Code/User/settings.json", "{oops"), ("Code/User/globalStorage/storage.json", "]")]);
    let whole = include_bytes!("data/state.vscdb");
    for len in [0, 20, 100, 4096, 5000, 9000, whole.len() - 1] {
        d.write("Code/User/globalStorage/state.vscdb", &whole[..len]);
        let u = UserSetup::load(&d.0.join("Code/User")).unwrap();
        assert_eq!(u.notes[0], "Skipped settings.json: key must be a string at line 1 column 2.");
    }
    assert!(UserSetup::load(&d.0).unwrap_err().ends_with("holds no settings of VS Code or a JetBrains IDE"));
    assert!(UserSetup::load(&d.0.join("none")).unwrap_err().ends_with("is not a folder"));
}

#[test]
fn jetbrains_setup() {
    let entry = |p: &str, t: u64| {
        format!(
            "<entry key=\"{p}\"><value><RecentProjectMetaInfo><option name=\"activationTimestamp\" value=\"{t}\" /><option name=\"build\" value=\"PY-1\" /></RecentProjectMetaInfo></value></entry>"
        )
    };
    let recent = format!(
        "<application><component name=\"RecentProjectsManager\"><option name=\"additionalInfo\"><map>{}{}{}</map></option></component></application>",
        entry("/work/old", 5),
        entry("/work/new", 1749240375438),
        entry("$APPLICATION_CONFIG_DIR$/light-edit", 9)
    );
    let d = Dir::new(&[
        ("CLion2025.1/options/recentProjects.xml", &recent),
        (
            "CLion2025.1/options/colors.scheme.xml",
            "<application><component name=\"EditorColorsManagerImpl\"><global_color_scheme name=\"_@user_Islands Dark\" /></component></application>",
        ),
        (
            "CLion2025.1/options/editor-font.xml",
            "<application><component name=\"DefaultFont\"><option name=\"VERSION\" value=\"1\" /><option name=\"FONT_SIZE\" value=\"14\" /><option name=\"FONT_SIZE_2D\" value=\"13.5\" /><option name=\"FONT_FAMILY\" value=\"Fira Code\" /></component></application>",
        ),
        (
            "CLion2025.1/options/mac/keymap.xml",
            "<application><component name=\"KeymapManager\"><active_keymap name=\"VSCode OSX\" /></component></application>",
        ),
        ("CLion2025.1/options/ui.lnf.xml", "<broken"),
    ]);
    let u = UserSetup::load(&d.0.join("CLion2025.1")).unwrap();
    assert_eq!(
        (u.app, u.name.as_str(), u.theme.as_deref(), u.font_family.as_deref(), u.font_size),
        (UserApp::JetBrains, "CLion 2025.1", Some("Islands Dark"), Some("Fira Code"), Some(13.5))
    );
    assert_eq!(
        (u.recent.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(), u.preset()),
        (vec!["/work/new".to_string(), "/work/old".into()], Preset::VsCode)
    );
    assert!(u.notes.is_empty(), "{:?}", u.notes);
}

#[test]
fn own_keys_go_over_the_preset() {
    let text = r#"[
      { "key": "ctrl+shift+d", "command": "editor.action.copyLinesDownAction", "when": "editorTextFocus && !editorReadonly" },
      { "key": "ctrl+p", "command": "-workbench.action.quickOpen" },
      { "key": "ctrl+e", "command": "workbench.action.quickOpen" },
      { "key": "ctrl+g", "command": "workbench.view.scm", "when": "!terminalFocus" },
      { "key": "ctrl+k ctrl+t", "command": "workbench.action.selectTheme" },
      { "key": "ctrl+j", "command": "editor.action.commentLine", "when": "inDebugMode || editorFocus" },
      { "key": "ctrl+hyper", "command": "undo" },
      { "key": "ctrl+m", "command": "-some.extension.thing" },
      { "key": "ctrl+m" }, 7,
    ]"#;
    let i = keymap::import_vscode_for(text, Os::Windows).unwrap();
    let b = |keys: &str, command: &str, when: Option<&str>| Binding {
        keys: keys.into(),
        command: command.into(),
        when: when.map(str::to_string),
    };
    assert_eq!(
        i.bindings,
        [
            b("ctrl-shift-d", "edit.duplicate-line", Some("editor")),
            b("ctrl-e", "file.quick-open", None),
            b("ctrl-g", "view.changes", Some("!terminal"))
        ]
    );
    assert_eq!(i.removed, [b("ctrl-p", "file.quick-open", None)]);
    assert_eq!(
        i.not_yet.iter().map(|n| (n.keys.as_str(), n.command.as_str(), n.reason.as_str())).collect::<Vec<_>>(),
        [
            ("ctrl+k ctrl+t", "workbench.action.selectTheme", "Kernel has no such command yet"),
            (
                "ctrl+j",
                "editor.action.commentLine",
                "it holds only when inDebugMode || editorFocus, which Kernel cannot tell yet"
            ),
            ("ctrl+hyper", "undo", "Kernel does not know the key \"hyper\""),
            ("ctrl+m", "", "it names no command"),
            ("", "", "it names no key"),
        ]
    );
    let all = i.over(keymap::bindings_for(Preset::VsCode, Os::Windows));
    assert_eq!(keymap::key_for(&all, "file.quick-open"), Some("ctrl-e"));
    assert_eq!(keymap::key_for(&all, "edit.duplicate-line"), Some("ctrl-shift-d"));
    assert!(!all.iter().any(|b| b.keys == "ctrl-p"));
    // Ctrl+D is an editor key in the preset. Without a `when`, theirs takes it all.
    let i = keymap::import_vscode_for(r#"[{"key": "ctrl+d", "command": "workbench.view.scm"}]"#, Os::Windows).unwrap();
    let all = i.over(keymap::bindings_for(Preset::VsCode, Os::Windows));
    assert_eq!(all.iter().filter(|b| b.keys == "ctrl-d").collect::<Vec<_>>(), [&b("ctrl-d", "view.changes", None)]);
    assert!(keymap::import_vscode("{}").is_err() && keymap::import_vscode("[").unwrap_err().contains("line 1"));
    assert_eq!(
        keymap::import_vscode("// Place your key bindings in this file\n[\n]").unwrap(),
        keymap::Import::default()
    );
}

/// Values VS Code's own files hold, so a slip of the hand shows.
#[test]
fn preset_keys() {
    let key = |p, os, c| keymap::key_for(&keymap::bindings_for(p, os), c).unwrap_or("none").to_string();
    for (c, code, jet, jet_mac) in [
        ("edit.delete-line", "ctrl-shift-k", "ctrl-y", "cmd-backspace"),
        ("edit.next-occurrence", "ctrl-d", "alt-j", "ctrl-g"),
        ("file.quick-open", "ctrl-p", "ctrl-shift-n", "cmd-shift-o"),
        ("palette.commands", "ctrl-shift-p", "ctrl-shift-a", "cmd-shift-a"),
        ("task.build", "ctrl-shift-b", "ctrl-f9", "cmd-f9"),
        ("file.save", "ctrl-s", "none", "none"),
    ] {
        assert_eq!(
            [
                key(Preset::VsCode, Os::Windows, c),
                key(Preset::JetBrains, Os::Linux, c),
                key(Preset::JetBrains, Os::Mac, c)
            ],
            [code, jet, jet_mac],
            "{c}"
        );
    }
    assert_eq!(
        [Os::Mac, Os::Windows, Os::Linux].map(|os| key(Preset::VsCode, os, "edit.format")),
        ["alt-shift-f", "alt-shift-f", "ctrl-shift-i"]
    );
}

#[test]
fn theme_with_include_and_scopes() {
    let d = Dir::new(&[
        (
            "t/base.json",
            r##"{"type": "dark", "colors": {"editor.background": "#101010", "editor.foreground": "#EEE", "panel.border": "#80808059"},
          "tokenColors": [{"scope": "comment", "settings": {"foreground": "#111111"}}, {"scope": ["keyword", "storage"], "settings": {"foreground": "#222222"}},
            {"scope": "constant.numeric, constant.language", "settings": {"foreground": "#333333"}}]}"##,
        ),
        (
            "t/top.json",
            r##"{ // a theme
          "name": "Top", "include": "./base.json", "colors": {"editor.selectionBackground": "#26477880;", "editorCursor.foreground": "red", "editorGutter.background": null},
          "tokenColors": [{"settings": {"foreground": "#999999"}}, {"scope": "comment.line", "settings": {"foreground": "#444"}}, {"scope": "comment", "settings": {"foreground": "#555555"}},
            {"scope": "keyword.operator", "settings": {"foreground": "#66666680"}}, {"scope": "string - string.regexp", "settings": {"foreground": "#777777"}}, {"scope": "source.css entity.name.tag", "settings": {"foreground": "#888888"}},
            {"scope": "string.quoted.doubled", "settings": {"foreground": "#000000"}}, {"scope": "variable", "settings": {"fontStyle": "italic"}},],}"##,
        ),
        ("t/loop.json", r#"{"include": "loop.json", "colors": {}}"#),
        ("t/lost.json", r#"{"include": "gone.json", "colors": {}}"#),
        ("t/icons.json", r#"{"iconDefinitions": {}}"#),
        ("t/plist.json", r##"{"name": "Quiet Light", "colors": {}, "tokenColors": "./x.tmTheme"}"##),
    ]);
    let t = theme::load(&d.0.join("t/top.json")).unwrap();
    let rgb = Color::rgb;
    assert_eq!(
        (t.name.as_deref(), t.dark, t.background, t.foreground),
        (Some("Top"), true, rgb(0x101010), rgb(0xEEEEEE))
    );
    assert_eq!(
        (t.selection, t.border),
        (Color { r: 0x26, g: 0x47, b: 0x78, a: 0x80 }, Color { r: 0x80, g: 0x80, b: 0x80, a: 0x59 })
    );
    // A colour that is none gives way to VS Code's default, with a note.
    assert_eq!(
        (t.cursor, t.gutter, t.notes.as_slice()),
        (
            rgb(0xAEAFAD),
            rgb(0x101010),
            ["editorCursor.foreground is \"red\", which is not a colour.".to_string()].as_slice()
        )
    );
    // The longer selector wins over the later one.
    assert_eq!(
        (t.comment, t.keyword, t.number, t.string),
        (rgb(0x444444), rgb(0x222222), rgb(0x333333), rgb(0x777777))
    );
    assert_eq!(
        (t.operator, t.tag, t.variable),
        (Color { r: 0x66, g: 0x66, b: 0x66, a: 0x80 }, rgb(0xEEEEEE), rgb(0xEEEEEE))
    );
    let err = |f: &str| theme::load(&d.0.join(f)).unwrap_err();
    assert!(err("t/loop.json").ends_with("includes itself"));
    assert!(err("t/lost.json").ends_with("which does not exist"));
    assert!(err("t/none.json").ends_with("does not exist"));
    assert!(err("t/icons.json").contains("not a colour theme"));
    let plist = theme::load(&d.0.join("t/plist.json")).unwrap();
    assert_eq!((plist.dark, plist.background, plist.notes.len()), (false, rgb(0xFFFFFF), 2));
    let alone = theme::parse(r#"{"include": "./a.json", "colors": {}}"#).unwrap();
    assert_eq!(
        alone.notes,
        ["It has no token colours, so all code has one colour.", "It builds on ./a.json, which was not read."]
    );
}

#[test]
fn colours() {
    let c = |r, g, b, a| Some(Color { r, g, b, a });
    for (s, want) in [
        ("#FFF", c(255, 255, 255, 255)),
        ("#0f08", c(0, 255, 0, 136)),
        (" #1e1E1e ;", c(30, 30, 30, 255)),
        ("1E1E1E00", c(30, 30, 30, 0)),
        ("#12345", None),
        ("#", None),
        ("", None),
        ("#é1", None),
        ("#+12", None),
    ] {
        assert_eq!(Color::parse(s), want, "{s}");
    }
    assert_eq!(Color::parse("#01020304").unwrap().to_u32(), 0x01020304);
    // Half of white over black: 255 * 128 / 255.
    assert_eq!(Color { r: 255, g: 255, b: 255, a: 128 }.over(Color::rgb(0)), Color::rgb(0x808080));
}

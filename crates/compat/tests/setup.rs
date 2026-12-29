//! Settings, launches and workspace files.

mod common;

use std::path::Path;

use common::{Dir, options};
use quarter_compat::{EditorSettings, Eol, Os, ProjectSetup};
use serde_json::json;

#[test]
fn user_then_folder_then_editorconfig() {
    let d = Dir::new(&[
        (
            ".vscode/settings.json",
            "{\n  // ours\n  \"editor.tabSize\": 2, \"editor.formatOnSave\": true, \"files.exclude\": {\"out\": true},\n  \"[python]\": {\"editor.tabSize\": 8, \"editor.rulers\": [88]},\n}",
        ),
        (
            ".editorconfig",
            "root = true\n[*]\nend_of_line = lf\ninsert_final_newline = true\n[*.py]\nindent_style = space\nindent_size = 4\n",
        ),
        ("fw/.editorconfig", "[*.{c,h}]\nindent_style = tab\ntab_width = 8\nend_of_line = unset\n"),
        ("lib/.editorconfig", "root = true\n[*]\nmax_line_length = 100\n"),
    ]);
    // A file above the project must not count past `root = true`.
    std::fs::write(d.0.parent().unwrap().join(".editorconfig"), "[*]\nindent_size = 7\n").unwrap();
    let mut o = options(Os::Linux);
    o.user_settings = json!({"editor.tabSize": 3, "editor.wordWrap": "on", "editor.fontFamily": "Fira Code", "editor.fontSize": 14, "files.trimTrailingWhitespace": true});
    let p = ProjectSetup::load_with(&d.0, &o);
    let base = EditorSettings {
        tab_size: Some(2),
        trim_trailing: Some(true),
        final_newline: Some(true),
        eol: Some(Eol::Lf),
        format_on_save: Some(true),
        word_wrap: Some(true),
        font_family: Some("Fira Code".into()),
        font_size: Some(14.0),
        ..Default::default()
    };
    assert_eq!(p.editor(Path::new("a.txt"), "plaintext"), base);
    let python = EditorSettings {
        tab_size: Some(4),
        insert_spaces: Some(true),
        rulers: vec![88],
        detect_indentation: Some(false),
        ..base.clone()
    };
    assert_eq!(p.editor(&d.0.join("src/a.py"), "python"), python);
    let c = EditorSettings {
        tab_size: Some(8),
        insert_spaces: Some(false),
        eol: None,
        detect_indentation: Some(false),
        ..base.clone()
    };
    assert_eq!(p.editor(Path::new("fw/src/../a.c"), "c"), c);
    // `lib` is a root of its own, so the folder above it has no say.
    assert_eq!(
        p.editor(Path::new("lib/a.c"), "c"),
        EditorSettings { final_newline: None, eol: None, rulers: vec![100], ..base }
    );
    assert!(p.files_excluded().contains(&"out".to_string()) && p.excluded().contains(&"**/node_modules".to_string()));
    let globs = p.exclude_globs();
    let hidden = |f: &str| globs.iter().any(|g| g.matches(f));
    assert_eq!([hidden("out/a.o"), hidden("web/node_modules/x"), hidden("src/out.c")], [true, true, false]);
}

const LAUNCH: &str = r#"{
  "version": "0.2.0",
  "configurations": [
    { "name": "gdb", "type": "cppdbg", "request": "launch", "program": "${workspaceFolder}/build/amp", "args": ["--f", "1 kHz"], "cwd": "${workspaceFolder}/build",
      "environment": [{ "name": "X", "value": "${env:CC}" }], "preLaunchTask": "build", "MIMode": "gdb",
      "windows": { "program": "${workspaceFolder}/build/amp.exe" } },
    { "name": "api", "type": "debugpy", "request": "launch", "module": "uvicorn", "args": ["app:app", "--port", 8000], "envFile": "${workspaceFolder}/.env" },
    { "name": "file", "type": "debugpy", "request": "launch", "program": "${file}" },
    { "name": "node", "type": "node", "request": "launch", "runtimeExecutable": "npm", "runtimeArgs": ["run", "dev"] },
    { "name": "lldb", "type": "lldb", "request": "launch", "cargo": { "args": ["build", "--bin=amp"], "filter": { "name": "amp" } }, "args": ["-v"] },
    { "name": "srv", "type": "go", "request": "launch", "mode": "auto", "program": "${workspaceFolder}/cmd/srv" },
    { "name": "web", "type": "chrome", "request": "launch", "url": "http://localhost:3000" },
    { "name": "odd", "type": "cortex-debug", "request": "launch", "program": "fw.elf" },
    { "name": "att", "type": "debugpy", "request": "attach", "connect": { "port": 5678 } },
    { "name": "empty", "type": "cppdbg", "request": "launch" },
    { "request": "launch" }
  ],
  "compounds": [{ "name": "full", "configurations": ["api", "web"] }]
}"#;

#[test]
fn launches() {
    let d = Dir::new(&[(".vscode/launch.json", LAUNCH)]);
    let p = d.load(Os::Linux);
    let lines: Vec<(String, Result<String, String>)> =
        p.launches.iter().map(|l| (l.name.clone(), l.command_for(Os::Linux).map(|c| d.short(&c)))).collect();
    let ok = |n: &str, c: &str| (n.to_string(), Ok(c.to_string()));
    let no = |n: &str, c: &str| (n.to_string(), Err(c.to_string()));
    assert_eq!(
        lines,
        [
            ok("gdb", "'ROOT/build/amp' --f '1 kHz'"),
            ok("api", "python3 -m uvicorn app:app --port 8000"),
            no("file", "Needs an open file."),
            ok("node", "npm run dev"),
            ok("lldb", "cargo run --bin=amp -- -v"),
            ok("srv", "go run 'ROOT/cmd/srv'"),
            no("web", "This opens http://localhost:3000 in a browser."),
            no("odd", "Kernel does not know how to start a \"cortex-debug\" configuration."),
        ]
    );
    let gdb = &p.launches[0];
    assert_eq!(
        (gdb.cwd.clone(), gdb.env.clone(), gdb.pre_task.as_deref()),
        (d.0.join("build"), vec![("X".to_string(), "clang".to_string())], Some("build"))
    );
    assert_eq!(p.launches[1].env_file, Some(d.0.join(".env")));
    let file = p.launches[2].for_file(&d.0.join("sim.py"), &d.0);
    assert_eq!(d.short(&file.command_for(Os::Linux).unwrap()), "python3 'ROOT/sim.py'");
    assert_eq!(
        p.notes,
        [
            "Skipped \"att\" in .vscode/launch.json: it attaches to a program that already runs.",
            "Skipped \"empty\" in .vscode/launch.json: it names no program.",
            "Skipped \"11\" in .vscode/launch.json: it has no type.",
            "Skipped \"full\" in .vscode/launch.json: it starts several configurations at once.",
        ]
    );
    assert!(d.load(Os::Windows).launches[0].program.ends_with("amp.exe"));
}

#[test]
fn workspace_files() {
    let d = Dir::new(&[
        (
            "amp.code-workspace",
            r#"{"folders": [{"path": "fw"}, {"path": "web", "name": "site"}, {"path": "gone"}, {"uri": "vscode-remote://x/y"}],
          "settings": {"editor.tabSize": 5, "editor.insertSpaces": true}, "tasks": {"version": "2.0.0", "tasks": [{"label": "both", "command": "ls '${workspaceFolder:site}'"}]},
          "launch": {"configurations": [{"name": "w", "type": "node", "request": "launch", "program": "a.js"}]}}"#,
        ),
        ("fw/Makefile", "all:\n"),
        ("fw/package.json", r#"{"scripts": {"build": "x"}}"#),
        ("web/package.json", r#"{"scripts": {"build": "x"}}"#),
        ("web/.vscode/settings.json", r#"{"editor.tabSize": 2}"#),
    ]);
    let p = ProjectSetup::load_with(&d.0.join("amp.code-workspace"), &options(Os::Linux));
    assert_eq!(p.root, d.0.join("fw"));
    assert_eq!(p.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["fw", "site"]);
    assert_eq!(
        p.tasks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["both", "npm: build", "make: all", "npm: build (site)"]
    );
    assert_eq!(d.short(&p.tasks[0].command), "ls 'ROOT/web'");
    assert_eq!(p.tasks[3].cwd, d.0.join("web"));
    assert_eq!(p.launches.len(), 1);
    assert_eq!(
        (p.editor(&d.0.join("fw/a.c"), "c").tab_size, p.editor(&d.0.join("web/a.c"), "c").tab_size),
        (Some(5), Some(2))
    );
    assert_eq!(
        p.notes.iter().map(|n| d.short(n)).collect::<Vec<_>>(),
        [
            "The folder ROOT/gone is in the workspace but not on the disk.",
            "Skipped a folder that is not on this machine: vscode-remote://x/y."
        ]
    );

    // The folder itself, with one workspace file in it: its settings hold too.
    let p = d.load(Os::Linux);
    assert_eq!((p.root.clone(), p.editor(Path::new("a.c"), "c").tab_size), (d.0.clone(), Some(5)));
    assert!(p.notes[0].starts_with("Settings and tasks come from amp.code-workspace."));
}

#[test]
fn a_folder_that_is_not_there() {
    let p = ProjectSetup::load_with(Path::new("/no/such/folder"), &options(Os::Linux));
    assert!(p.tasks.is_empty() && p.launches.is_empty());
    assert_eq!(p.notes.len(), 1);
}

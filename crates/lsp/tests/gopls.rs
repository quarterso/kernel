//! A second server, so the client is not shaped around clangd alone: gopls asks for settings,
//! reports progress, and leaves the edits of its actions for later.

mod support;

use quarter_lsp::*;
use support::*;

const MAIN: &str = "package main\n\nfunc add(a, b int) int { return a + b }\n\nfunc main() {\n\tfmt.Println(add(1, \"2\"))\n}\n";

#[test]
fn real() {
    let spec = servers_for("go").remove(0);
    if find(&spec).is_none() {
        println!("skipped: gopls is not installed. {}", spec.install_hint);
        return;
    }
    let folder = Folder::new(&[("go.mod", "module example.com/x\n\ngo 1.21\n"), ("main.go", MAIN)]);
    let main = folder.0.join("main.go");
    let (on_event, events) = Events::new();
    let client = Client::start(spec, &folder.0, on_event).unwrap();
    client.did_open(&main, "go", MAIN);
    let caps = events.ready();
    assert_eq!(caps.server, "gopls");
    let mut progress = 0;
    let items = events.until("both errors", |event| match event {
        LspEvent::Diagnostics { items, .. } if items.len() >= 2 => Some(items),
        LspEvent::Progress { .. } => {
            progress += 1;
            None
        }
        _ => None,
    });
    assert!(progress > 0);
    assert!(items.iter().any(|d| d.message.contains("fmt")) && items.iter().any(|d| d.source.as_deref() == Some("compiler")));
    let place = wait(|done| client.definition(&main, at(MAIN, "add(1", 1), done)).unwrap();
    assert_eq!((&place[0].path, place[0].range.start), (&main, at(MAIN, "add", 0)));
    let edit = wait(|done| client.rename(&main, at(MAIN, "add(1", 1), "sum", done)).unwrap();
    assert_eq!(edit.files[0].edits.len(), 2);
    let actions = wait(|done| client.code_actions(&main, at(MAIN, "fmt", 0)..at(MAIN, "fmt", 0), done)).unwrap();
    let imports = actions.iter().find(|a| a.kind.as_deref() == Some("source.organizeImports") || a.title.contains("fmt"));
    let edit = wait(|done| client.apply(imports.unwrap_or_else(|| panic!("{actions:#?}")), done)).unwrap();
    let new = apply_edits(MAIN, &edit.files[0].edits, Encoding::Utf16).unwrap();
    assert!(new.contains("import \"fmt\""), "{new}");
}

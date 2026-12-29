//! Protocol JSON to the types in `types.rs`. Missing or odd fields give a default or drop the one
//! entry they belong to. They never drop the whole answer, and they never panic.

use std::ops::Range;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::paths::PathMap;
use crate::snippet::parse_snippet;
use crate::types::*;

pub fn number(value: &Value) -> u32 {
    value.as_u64().map_or(0, |n| n.min(u32::MAX as u64) as u32)
}

pub fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

fn strings(value: &Value) -> Vec<String> {
    list(value).iter().filter_map(text).collect()
}

pub fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub fn pos(value: &Value) -> Option<LspPos> {
    value.is_object().then(|| LspPos::new(number(&value["line"]), number(&value["character"])))
}

pub fn range(value: &Value) -> Option<Range<LspPos>> {
    Some(pos(&value["start"])?..pos(&value["end"])?)
}

pub fn pos_json(pos: LspPos) -> Value {
    json!({ "line": pos.line, "character": pos.character })
}

pub fn range_json(range: &Range<LspPos>) -> Value {
    json!({ "start": pos_json(range.start), "end": pos_json(range.end) })
}

pub fn capabilities(result: &Value, fallback_name: &str) -> Capabilities {
    let caps = &result["capabilities"];
    // A provider is `true`, or an object with options.
    let has = |name: &str| caps[name].is_object() || caps[name] == Value::Bool(true);
    let sync = &caps["textDocumentSync"];
    let legend = &caps["semanticTokensProvider"]["legend"];
    let names = |value: &Value| list(value).iter().map(|n| Arc::from(n.as_str().unwrap_or(""))).collect();
    // Older clangd answers with `offsetEncoding` outside the capabilities.
    let encoding = caps["positionEncoding"].as_str().or(result["offsetEncoding"].as_str());
    Capabilities {
        server: text(&result["serverInfo"]["name"]).unwrap_or_else(|| fallback_name.to_string()),
        server_version: text(&result["serverInfo"]["version"]),
        encoding: if encoding == Some("utf-8") { Encoding::Utf8 } else { Encoding::Utf16 },
        incremental: sync.as_u64().or(sync["change"].as_u64()) == Some(2),
        completion: has("completionProvider"),
        completion_triggers: strings(&caps["completionProvider"]["triggerCharacters"]),
        completion_resolve: caps["completionProvider"]["resolveProvider"] == true,
        hover: has("hoverProvider"),
        signature_help: has("signatureHelpProvider"),
        signature_triggers: strings(&caps["signatureHelpProvider"]["triggerCharacters"]),
        definition: has("definitionProvider"),
        declaration: has("declarationProvider"),
        type_definition: has("typeDefinitionProvider"),
        implementation: has("implementationProvider"),
        references: has("referencesProvider"),
        document_symbols: has("documentSymbolProvider"),
        workspace_symbols: has("workspaceSymbolProvider"),
        rename: has("renameProvider"),
        prepare_rename: caps["renameProvider"]["prepareProvider"] == true,
        format: has("documentFormattingProvider"),
        format_range: has("documentRangeFormattingProvider"),
        code_actions: has("codeActionProvider"),
        code_action_resolve: caps["codeActionProvider"]["resolveProvider"] == true,
        inlay_hints: has("inlayHintProvider"),
        document_highlight: has("documentHighlightProvider"),
        semantic_tokens: has("semanticTokensProvider"),
        token_types: names(&legend["tokenTypes"]),
        token_modifiers: names(&legend["tokenModifiers"]),
    }
}

pub fn diagnostic(value: &Value, map: &PathMap) -> Option<Diagnostic> {
    let mut message = value["message"].as_str()?.trim().to_string();
    let mut fixes_known = value["codeActions"].as_array().is_some_and(|fixes| !fixes.is_empty());
    // clangd says it in the text when the client cannot take the fixes themselves.
    for note in [" (fix available)", " (fixes available)"] {
        if let Some(at) = message.find(note) {
            message.replace_range(at..at + note.len(), "");
            fixes_known = true;
        }
    }
    let related = list(&value["relatedInformation"]).iter().filter_map(|item| {
        let place = location(&item["location"], map)?;
        Some((place.path, place.range, text(&item["message"]).unwrap_or_default()))
    });
    let code = &value["code"];
    Some(Diagnostic {
        range: range(&value["range"])?,
        severity: match value["severity"].as_u64() {
            Some(2) => Severity::Warning,
            Some(3) => Severity::Info,
            Some(4) => Severity::Hint,
            _ => Severity::Error,
        },
        message,
        code: text(code).or_else(|| code.as_i64().map(|n| n.to_string())).filter(|code| !code.is_empty()),
        source: text(&value["source"]),
        related: related.collect(),
        fixes_known,
    })
}

/// A string, a `MarkupContent`, an old `MarkedString`, or a list of those.
fn markdown(value: &Value) -> Option<String> {
    let found = match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(markdown).collect::<Vec<_>>().join("\n\n"),
        Value::Object(_) => {
            let body = value["value"].as_str()?;
            match value["language"].as_str() {
                Some(language) => format!("```{language}\n{body}\n```"),
                None => body.to_string(),
            }
        }
        _ => return None,
    };
    Some(found).filter(|text| !text.trim().is_empty())
}

pub fn hover(value: &Value) -> Option<Hover> {
    Some(Hover { markdown: markdown(&value["contents"])?, range: range(&value["range"]) })
}

pub fn completions(value: &Value) -> Vec<Completion> {
    let items = if value.is_array() { value } else { &value["items"] };
    let incomplete = value["isIncomplete"] == true;
    list(items)
        .iter()
        .filter_map(|item| completion(item).map(|found| Completion { incomplete, ..found }))
        .collect()
}

pub fn completion(item: &Value) -> Option<Completion> {
    let raw_label = item["label"].as_str()?;
    // clangd puts a space or a dot in front to show whether an #include comes along.
    let label = raw_label.trim_start_matches([' ', '\u{2022}']).to_string();
    let edit = &item["textEdit"];
    let new = edit["newText"].as_str().or(item["insertText"].as_str()).unwrap_or(&label).to_string();
    let insert = if item["insertTextFormat"] == 2 { Insert::Snippet(parse_snippet(&new)) } else { Insert::Plain(new) };
    let more = item["labelDetails"]["detail"].as_str().map(str::trim).filter(|d| !d.is_empty()).map(str::to_string);
    Some(Completion {
        kind: CompletionKind::from_number(item["kind"].as_u64().unwrap_or(0)),
        detail: text(&item["detail"]).filter(|d| !d.is_empty()).or(more),
        documentation: markdown(&item["documentation"]),
        insert,
        // `insert` is the safe half of an edit that offers insert and replace.
        replace: range(&edit["range"]).or_else(|| range(&edit["insert"])),
        sort: text(&item["sortText"]).unwrap_or_else(|| label.clone()),
        filter: text(&item["filterText"]).unwrap_or_else(|| label.clone()),
        extra_edits: text_edits(&item["additionalTextEdits"]),
        deprecated: item["deprecated"] == true || list(&item["tags"]).iter().any(|tag| tag == 1),
        incomplete: false,
        raw: item.clone(),
        label,
    })
}

pub fn text_edits(value: &Value) -> Vec<TextEdit> {
    let edit = |item: &Value| Some(TextEdit { range: range(&item["range"])?, text: text(&item["newText"])? });
    list(value).iter().filter_map(edit).collect()
}

pub fn signature_help(value: &Value) -> Option<SignatureHelp> {
    let shared = value["activeParameter"].as_u64();
    let signatures: Vec<Signature> = list(&value["signatures"]).iter().filter_map(|item| signature(item, shared)).collect();
    let last = signatures.len().checked_sub(1)?;
    let active = (number(&value["activeSignature"]) as usize).min(last);
    Some(SignatureHelp { signatures, active })
}

fn signature(item: &Value, shared: Option<u64>) -> Option<Signature> {
    let label = text(&item["label"])?;
    let mut from = 0;
    let parameters: Vec<Parameter> = list(&item["parameters"])
        .iter()
        .map(|param| {
            let place = match &param["label"] {
                // Counted in UTF-16, whatever the encoding of positions is.
                Value::Array(ends) if ends.len() == 2 => {
                    let at = |n: u32| crate::edits::offset_at(&label, LspPos::new(0, n), Encoding::Utf16);
                    let (start, end) = (at(number(&ends[0])), at(number(&ends[1])));
                    start.min(end)..end
                }
                // Look after the one before, because "int a, int b" has names inside types.
                Value::String(name) => match label[from..].find(name.as_str()) {
                    Some(at) => from + at..from + at + name.len(),
                    None => 0..0,
                },
                _ => 0..0,
            };
            from = from.max(place.end);
            Parameter { label: place, documentation: markdown(&param["documentation"]) }
        })
        .collect();
    let active = item["activeParameter"].as_u64().or(shared).unwrap_or(0) as usize;
    Some(Signature {
        documentation: markdown(&item["documentation"]),
        active_parameter: (active < parameters.len()).then_some(active),
        parameters,
        label,
    })
}

/// A `Location` or a `LocationLink`.
fn location(value: &Value, map: &PathMap) -> Option<Location> {
    if let Some(uri) = value["targetUri"].as_str() {
        let range = range(&value["targetSelectionRange"]).or_else(|| range(&value["targetRange"]))?;
        return Some(Location { path: map.path_of(uri)?, range });
    }
    Some(Location { path: map.path_of(value["uri"].as_str()?)?, range: range(&value["range"])? })
}

pub fn locations(value: &Value, map: &PathMap) -> Vec<Location> {
    match value {
        Value::Array(items) => items.iter().filter_map(|item| location(item, map)).collect(),
        one => location(one, map).into_iter().collect(),
    }
}

/// Deeper than any real file. The JSON reader has its own limit of 128 levels.
pub fn symbols(value: &Value) -> Vec<Symbol> {
    list(value)
        .iter()
        .filter_map(|item| {
            // Servers that do not nest send a `location` instead of a range.
            let whole = range(&item["range"]).or_else(|| range(&item["location"]["range"]))?;
            Some(Symbol {
                name: text(&item["name"])?,
                detail: text(&item["detail"]).filter(|d| !d.is_empty()),
                kind: SymbolKind::from_number(item["kind"].as_u64().unwrap_or(0)),
                selection: range(&item["selectionRange"]).unwrap_or_else(|| whole.clone()),
                range: whole,
                children: symbols(&item["children"]),
            })
        })
        .collect()
}

pub fn workspace_symbols(value: &Value, map: &PathMap) -> Vec<WorkspaceSymbol> {
    let symbol = |item: &Value| {
        Some(WorkspaceSymbol {
            name: text(&item["name"])?,
            kind: SymbolKind::from_number(item["kind"].as_u64().unwrap_or(0)),
            container: text(&item["containerName"]).filter(|c| !c.is_empty()),
            location: location(&item["location"], map)?,
        })
    };
    list(value).iter().filter_map(symbol).collect()
}

/// Unlike the rest of this file, this refuses what it cannot read: half a rename breaks the code.
pub fn workspace_edit(value: &Value, map: &PathMap) -> Result<WorkspaceEdit, String> {
    let mut out = WorkspaceEdit::default();
    let mut add = |uri: Option<&str>, version: Option<i32>, edits: &Value| {
        let path = uri.and_then(|uri| map.path_of(uri)).ok_or("the change names a file we cannot open")?;
        let count = list(edits).len();
        let edits = text_edits(edits);
        if edits.len() != count {
            return Err("the change could not be read, so nothing was changed");
        }
        out.files.push(FileEdits { path, version, edits });
        Ok(())
    };
    if let Some(changes) = value["documentChanges"].as_array() {
        for change in changes {
            if change["kind"].is_string() {
                return Err("this change also creates, renames or deletes files, which is not supported".into());
            }
            let document = &change["textDocument"];
            add(document["uri"].as_str(), document["version"].as_i64().map(|v| v as i32), &change["edits"])?;
        }
    } else if let Some(changes) = value["changes"].as_object() {
        for (uri, edits) in changes {
            add(Some(uri), None, edits)?;
        }
    }
    Ok(out)
}

pub fn actions(value: &Value, map: &PathMap) -> Vec<Action> {
    let action = |item: &Value| {
        Some(Action {
            title: text(&item["title"])?,
            kind: text(&item["kind"]),
            preferred: item["isPreferred"] == true,
            disabled: text(&item["disabled"]["reason"]),
            edit: if item["edit"].is_object() { Some(workspace_edit(&item["edit"], map).ok()?) } else { None },
            raw: item.clone(),
        })
    };
    list(value).iter().filter_map(action).collect()
}

pub fn inlay_hints(value: &Value) -> Vec<InlayHint> {
    let hint = |item: &Value| {
        let label = match &item["label"] {
            Value::Array(parts) => parts.iter().filter_map(|part| part["value"].as_str()).collect(),
            one => text(one)?,
        };
        Some(InlayHint {
            pos: pos(&item["position"])?,
            label,
            kind: match item["kind"].as_u64() {
                Some(1) => InlayKind::Type,
                Some(2) => InlayKind::Parameter,
                _ => InlayKind::Other,
            },
            pad_left: item["paddingLeft"] == true,
            pad_right: item["paddingRight"] == true,
        })
    };
    list(value).iter().filter_map(hint).collect()
}

pub fn highlights(value: &Value) -> Vec<Highlight> {
    let highlight = |item: &Value| {
        Some(Highlight {
            range: range(&item["range"])?,
            kind: match item["kind"].as_u64() {
                Some(2) => HighlightKind::Read,
                Some(3) => HighlightKind::Write,
                _ => HighlightKind::Text,
            },
        })
    };
    list(value).iter().filter_map(highlight).collect()
}

/// Five numbers per token: lines down, columns along, length, type, and modifiers as bits.
pub fn semantic_tokens(value: &Value, caps: &Capabilities) -> Vec<SemanticToken> {
    let (mut line, mut column) = (0u32, 0u32);
    let mut out = Vec::new();
    for five in list(&value["data"]).as_chunks::<5>().0 {
        let [down, along, length, kind, bits] = five.each_ref().map(number);
        line = line.saturating_add(down);
        column = if down == 0 { column.saturating_add(along) } else { along };
        let Some(kind) = caps.token_types.get(kind as usize) else { continue };
        let modifiers = caps.token_modifiers.iter().take(32).enumerate();
        out.push(SemanticToken {
            range: LspPos::new(line, column)..LspPos::new(line, column.saturating_add(length)),
            kind: kind.clone(),
            modifiers: modifiers.filter(|(bit, _)| bits & (1 << bit) != 0).map(|(_, name)| name.clone()).collect(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Anything at all in any answer must come out as something, not as a panic.
    #[test]
    fn odd_answers_do_not_panic() {
        let map = PathMap::Wsl { share: r"\\wsl$\U".into() };
        let caps = Capabilities { token_types: vec!["a".into()], ..Default::default() };
        let odd = [
            json!(null), json!(true), json!(-1), json!(""), json!([]), json!({}), json!([null, 1, "x", [], {}]),
            json!({"items": [{"label": 1}, {"label": "", "textEdit": 3}], "data": [1, 2, 3, 4]}),
            json!({"data": [4294967295u64, 4294967295u64, 4294967295u64, 0, 4294967295u64, 9, 9, 9, 9, 9]}),
            json!({"signatures": [{"label": "\u{1f600}f", "parameters": [{"label": [1, 99]}, {"label": [3, 0]}, {"label": "zz"}, {}]}], "activeSignature": 99}),
            json!([{"name": "a", "range": {"start": {"line": -1}, "end": {"line": 1e30}}, "children": [[]]}]),
            json!({"changes": {"nonsense": [], "file:///a": 3}}),
            json!({"capabilities": {"textDocumentSync": "x", "semanticTokensProvider": {"legend": 4}}}),
        ];
        for value in &odd {
            capabilities(value, "x");
            diagnostic(value, &map);
            hover(value);
            completions(value);
            completion(value);
            signature_help(value);
            locations(value, &map);
            symbols(value);
            workspace_symbols(value, &map);
            let _ = workspace_edit(value, &map);
            actions(value, &map);
            inlay_hints(value);
            highlights(value);
            semantic_tokens(value, &caps);
        }
    }

    #[test]
    fn half_a_workspace_edit_is_refused() {
        let map = PathMap::Wsl { share: r"\\wsl$\U".into() };
        let good = json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": "x"});
        let ok = workspace_edit(&json!({"changes": {"file:///home/a.c": [good]}}), &map).unwrap();
        assert_eq!(ok.files[0].path.to_string_lossy(), r"\\wsl$\U\home\a.c");
        assert!(workspace_edit(&json!({"changes": {"file:///a": [good, {"newText": "x"}]}}), &map).is_err());
        assert!(workspace_edit(&json!({"changes": {"untitled:1": [good]}}), &map).is_err());
        assert!(workspace_edit(&json!({"documentChanges": [{"kind": "delete", "uri": "file:///a"}]}), &map).is_err());
    }

    #[test]
    fn parameters_by_name_and_by_offset() {
        let help = json!({"activeParameter": 1, "signatures": [
            {"label": "f(int a, int b)", "parameters": [{"label": "int a"}, {"label": "int b"}]},
            {"label": "g(\u{e9}x, y)", "parameters": [{"label": [2, 4]}, {"label": [6, 7]}]},
        ]});
        let help = signature_help(&help).unwrap();
        let shown = |s: &Signature| s.parameters.iter().map(|p| s.label[p.label.clone()].to_string()).collect::<Vec<_>>();
        assert_eq!(shown(&help.signatures[0]), ["int a", "int b"]);
        assert_eq!(shown(&help.signatures[1]), ["\u{e9}x", "y"]);
        assert_eq!(help.signatures[0].active_parameter, Some(1));
    }
}

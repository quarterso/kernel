//! What the client hands to the window code. Plain data, no protocol words.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use crate::snippet::Snippet;

/// A place in a file. `line` counts from 0. `character` counts from 0 in the units that
/// [`crate::Client::encoding`] names: UTF-16 units unless the server agreed to UTF-8 bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LspPos {
    pub line: u32,
    pub character: u32,
}

impl LspPos {
    pub fn new(line: u32, character: u32) -> Self {
        LspPos { line, character }
    }
}

/// The unit of [`LspPos::character`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Encoding {
    #[default]
    Utf16,
    Utf8,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LspEvent {
    /// The server answered and has every open document. Sent again after each restart.
    Ready(Capabilities),
    /// The full list for one file. It replaces the list before it; an empty list clears the file.
    Diagnostics { path: PathBuf, version: Option<i32>, items: Vec<Diagnostic> },
    Progress { title: String, percent: Option<u32>, done: bool },
    Message { level: MessageLevel, text: String },
    /// The server is gone and will not be started again. The text says why.
    Exited(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MessageLevel {
    Error,
    Warning,
    Info,
    /// For a log panel, not for the person's attention.
    Log,
}

/// What the server said it can do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Capabilities {
    /// For example "clangd", with its version if it gave one.
    pub server: String,
    pub server_version: Option<String>,
    pub encoding: Encoding,
    /// The server takes edits instead of whole files. The client uses this by itself.
    pub incremental: bool,
    pub completion: bool,
    /// Ask for completion again after one of these is typed, with [`Trigger::Character`].
    pub completion_triggers: Vec<String>,
    pub completion_resolve: bool,
    pub hover: bool,
    pub signature_help: bool,
    pub signature_triggers: Vec<String>,
    pub definition: bool,
    pub declaration: bool,
    pub type_definition: bool,
    pub implementation: bool,
    pub references: bool,
    pub document_symbols: bool,
    pub workspace_symbols: bool,
    pub rename: bool,
    pub prepare_rename: bool,
    pub format: bool,
    pub format_range: bool,
    pub code_actions: bool,
    pub code_action_resolve: bool,
    pub inlay_hints: bool,
    pub document_highlight: bool,
    pub semantic_tokens: bool,
    pub(crate) token_types: Vec<Arc<str>>,
    pub(crate) token_modifiers: Vec<Arc<str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub range: Range<LspPos>,
    pub severity: Severity,
    pub message: String,
    /// For example "-Wunused-variable" or "undeclared_var_use".
    pub code: Option<String>,
    /// Who found it, for example "clang" or "clang-tidy".
    pub source: Option<String>,
    /// Other places that explain this one, such as the first declaration.
    pub related: Vec<(PathBuf, Range<LspPos>, String)>,
    /// The server already said it has a fix. `false` means it did not say, not that there is none:
    /// ask [`crate::Client::code_actions`] to know.
    pub fixes_known: bool,
}

/// Why completion was asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trigger {
    /// The person pressed the shortcut or typed a letter.
    #[default]
    Invoked,
    /// One of [`Capabilities::completion_triggers`] was typed.
    Character(char),
    /// The last list had [`Completion::incomplete`] set and more was typed.
    Incomplete,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Completion {
    pub label: String,
    pub kind: CompletionKind,
    /// Short, such as a type or a signature.
    pub detail: Option<String>,
    /// Markdown.
    pub documentation: Option<String>,
    pub insert: Insert,
    /// The text to replace. `None`: replace the word before the cursor.
    pub replace: Option<Range<LspPos>>,
    /// Order the list by this, then by label.
    pub sort: String,
    /// Match what was typed against this, not against `label`.
    pub filter: String,
    /// Edits elsewhere in the same file, such as a missing `#include`. Positions are from before
    /// the completion goes in.
    pub extra_edits: Vec<TextEdit>,
    pub deprecated: bool,
    /// The server cut this list short. Ask again as the person types more.
    pub incomplete: bool,
    /// The server's own item, which `resolve` sends back. Not for display.
    pub raw: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Insert {
    Plain(String),
    Snippet(Snippet),
}

impl Insert {
    /// The text that goes into the buffer, without the tab stops.
    pub fn text(&self) -> &str {
        match self {
            Insert::Plain(text) => text,
            Insert::Snippet(snippet) => &snippet.text,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<LspPos>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hover {
    pub markdown: String,
    pub range: Option<Range<LspPos>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignatureHelp {
    /// Never empty.
    pub signatures: Vec<Signature>,
    /// Always a valid index into `signatures`.
    pub active: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signature {
    pub label: String,
    pub documentation: Option<String>,
    pub parameters: Vec<Parameter>,
    /// The parameter under the cursor, if it is one of `parameters`.
    pub active_parameter: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parameter {
    /// Bytes of [`Signature::label`], safe to slice with. Empty if the server's label was not found.
    pub label: Range<usize>,
    pub documentation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Location {
    pub path: PathBuf,
    pub range: Range<LspPos>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Symbol {
    pub name: String,
    pub detail: Option<String>,
    pub kind: SymbolKind,
    /// The whole thing, body included.
    pub range: Range<LspPos>,
    /// Just the name.
    pub selection: Range<LspPos>,
    pub children: Vec<Symbol>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceSymbol {
    pub name: String,
    pub kind: SymbolKind,
    pub container: Option<String>,
    pub location: Location,
}

/// Edits to one or more files. The window code shows them, then applies them with
/// [`crate::apply_edits`]. Files that are not open have to be read first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceEdit {
    pub files: Vec<FileEdits>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEdits {
    pub path: PathBuf,
    /// The document version the edits were made for, if the server said.
    pub version: Option<i32>,
    pub edits: Vec<TextEdit>,
}

/// One entry of the light bulb menu. Give it to [`crate::Client::apply`] to get its edits.
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub title: String,
    /// For example "quickfix" or "refactor.extract".
    pub kind: Option<String>,
    /// The fix to apply when the person does not choose.
    pub preferred: bool,
    /// Why it cannot be used here, if it cannot.
    pub disabled: Option<String>,
    /// Known already for most quick fixes. `None`: [`crate::Client::apply`] gets it.
    pub edit: Option<WorkspaceEdit>,
    /// The server's own action. Not for display.
    pub raw: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatOptions {
    pub tab_size: u32,
    pub insert_spaces: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        FormatOptions { tab_size: 4, insert_spaces: true }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct InlayHint {
    pub pos: LspPos,
    pub label: String,
    pub kind: InlayKind,
    pub pad_left: bool,
    pub pad_right: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlayKind {
    Type,
    Parameter,
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Highlight {
    pub range: Range<LspPos>,
    pub kind: HighlightKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HighlightKind {
    Text,
    Read,
    Write,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SemanticToken {
    pub range: Range<LspPos>,
    /// The server's word, for example "function", "macro" or "parameter".
    pub kind: Arc<str>,
    pub modifiers: Vec<Arc<str>>,
}

/// An enum for a numbered list in the protocol, with a fallback for numbers we do not know.
macro_rules! numbered {
    ($(#[$doc:meta])* $name:ident, $other:ident, $($variant:ident = $n:literal),+ $(,)?) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($variant,)+ $other }
        impl $name {
            pub(crate) fn from_number(n: u64) -> Self {
                match n { $($n => $name::$variant,)+ _ => $name::$other }
            }
        }
    };
}

numbered!(
    /// What a completion is, for its icon.
    CompletionKind, Unknown,
    Text = 1, Method = 2, Function = 3, Constructor = 4, Field = 5, Variable = 6, Class = 7,
    Interface = 8, Module = 9, Property = 10, Unit = 11, Value = 12, Enum = 13, Keyword = 14,
    Snippet = 15, Color = 16, File = 17, Reference = 18, Folder = 19, EnumMember = 20,
    Constant = 21, Struct = 22, Event = 23, Operator = 24, TypeParameter = 25,
);

numbered!(
    /// What a symbol is, for its icon.
    SymbolKind, Unknown,
    File = 1, Module = 2, Namespace = 3, Package = 4, Class = 5, Method = 6, Property = 7,
    Field = 8, Constructor = 9, Enum = 10, Interface = 11, Function = 12, Variable = 13,
    Constant = 14, String = 15, Number = 16, Boolean = 17, Array = 18, Object = 19, Key = 20,
    Null = 21, EnumMember = 22, Struct = 23, Event = 24, Operator = 25, TypeParameter = 26,
);

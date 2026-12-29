//! The text editor's engine: a buffer with many cursors, edits with undo, find, and in [`syntax`] the
//! colours and the outline. It draws nothing. See the README for the API by example.

// The examples in the README run as tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

mod buffer;
mod cursors;
mod edits;
mod find;
mod indent;
mod pos;
pub mod syntax;

pub use buffer::{Buffer, Clip};
pub use cursors::Motion;
pub use find::FindQuery;
pub use indent::Indent;
pub use pos::{Pos, Selection};
pub use syntax::{CommentStyle, Highlighter, Language, Span, Symbol, SymbolKind, TokenKind};

//! Colours and the outline. Most languages go through tree-sitter. SPICE and assembly have small line tokenizers.

mod assembly;
mod grammar;
mod highlight;
mod language;
mod more;
mod simple;
mod spice;
mod symbols;

pub use highlight::Highlighter;
pub use language::{CommentStyle, Language};
pub use symbols::{Symbol, SymbolKind, symbols};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TokenKind {
    Keyword,
    Function,
    Type,
    String,
    Number,
    Comment,
    Constant,
    Variable,
    Property,
    Operator,
    Punctuation,
    Attribute,
    Tag,
    Escape,
    Preprocessor,
    Heading,
    Link,
    Plain,
}

/// A coloured part of one line, in bytes from the start of that line. Text without a span is plain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

/// Where each line starts. A line ends at LF, as in [`crate::Buffer`].
pub(crate) fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0).chain(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1)).collect()
}

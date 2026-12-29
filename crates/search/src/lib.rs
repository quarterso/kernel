#![doc = include_str!("../README.md")]

mod fuzzy;
mod index;
mod text;
mod walk;

pub use index::{FileHit, FileIndex, MAX_FILES};
pub use text::{Edit, FileEdits, Replacements, SearchSummary, TextHit, TextQuery, apply_edits, replacements, search_many, search_text};

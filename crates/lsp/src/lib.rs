//! A language server client over stdio. No async runtime: the caller hands over callbacks, and
//! they run on the client's own threads. See the README for examples.
//!
//! Rules the rest of the crate keeps:
//! - No call on [`Client`] waits for the server. Dropping the client is the one exception, and that
//!   wait is bounded (see [`Client`]).
//! - Servers never write files. Rename, format and code actions hand back edits.
//! - Nothing a server sends can panic the app. A message we cannot read is an `Err` or is skipped.

mod client;
mod database;
mod edits;
mod flags;
mod launch;
mod parse;
mod paths;
mod python;
mod servers;
mod snippet;
mod types;
mod wire;

pub use client::{Client, RequestId, StartOptions};
pub use database::{database_for, query_drivers, query_drivers_with, windows_words};
pub use edits::{apply_edits, offset_at, pos_at};
pub use flags::{MakeFlags, compile_flags_from_makefile, read_makefile};
pub use servers::{ServerSpec, all_servers, find, find_for, servers_for};
pub use snippet::{Snippet, TabStop, parse_snippet};
pub use types::*;

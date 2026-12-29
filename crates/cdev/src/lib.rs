//! What a C student needs around the editor: builds explained in plain words, Makefile targets, memory checks,
//! a debugger with a picture of memory, clang-format, and WSL on Windows. No window code lives here.
//!
//! Rules that hold in every module:
//! - Nothing panics on odd input. A tool that is missing gives a sentence that says so.
//! - A child process ends when the value that owns it is dropped.
//! - An empty path or a line of 0 means the tool did not say where.

pub mod build;
pub mod debug;
pub mod format;
pub mod look;
pub mod make;
pub mod memory;
pub mod picture;
pub mod plain;
pub mod proc;
pub mod program;
mod source;
pub mod wsl;

/// Compiles the example in the README, so it stays true.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

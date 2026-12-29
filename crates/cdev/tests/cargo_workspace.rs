//! Where Cargo puts the programs of a member of a workspace. A test binary of its own with one test in it, so that it
//! may take CARGO_TARGET_DIR away: whoever runs the tests may have set one.
#![cfg(unix)]

mod common;

use common::{Folder, GO_ON};
use quarter_cdev::build::{BuildRequest, run};
use quarter_cdev::program::{built, programs, way};

/// The workspace holds crates/foo and crates/bar, each with a main.rs. Opened is crates/foo: `cargo build` there puts
/// foo into target/debug of the workspace, two folders up, and that one has to be found. bar was built later, so it is
/// the newest program there, and it is not the one of this folder.
#[test]
fn the_program_of_a_workspace_member_is_found_where_cargo_put_it() {
    // SAFETY: the only test of this binary, before it starts anything.
    unsafe { std::env::remove_var("CARGO_TARGET_DIR") };
    let folder = Folder::new();
    let put = |name: &str, text: &str| {
        std::fs::create_dir_all(folder.0.join(name).parent().unwrap()).unwrap();
        folder.write(name, text);
    };
    put("Cargo.toml", "[workspace]\nmembers = [\"crates/foo\", \"crates/bar\"]\nresolver = \"2\"\n");
    for name in ["foo", "bar"] {
        put(&format!("crates/{name}/Cargo.toml"), &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"));
        put(&format!("crates/{name}/src/main.rs"), "fn main() {}\n");
    }
    let (foo, bar) = (folder.0.join("crates/foo"), folder.0.join("crates/bar"));
    let build = |cwd: &std::path::Path| {
        let request = BuildRequest { command: "cargo build --offline".into(), cwd: cwd.to_path_buf(), env: vec![] };
        let result = run(&request, &GO_ON, |_| {});
        assert!(result.ok, "{}", result.output);
    };
    let found = || programs(&foo, &built(&foo, way(&foo)));
    build(&foo);
    build(&bar);
    assert_eq!(found(), [folder.0.join("target/debug/foo")]);

    // A target folder set in .cargo/config.toml is found too.
    put(".cargo/config.toml", "[build]\ntarget-dir = \"out\"\n");
    build(&foo);
    assert_eq!(found(), [folder.0.join("out/debug/foo")]);
}

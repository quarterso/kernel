//! Prints what Kernel would take from a project, a theme file or this machine.
//!   cargo run -p quarter-compat --example look -- ~/code/project
//!   cargo run -p quarter-compat --example look -- theme.json
//!   cargo run -p quarter-compat --example look -- "~/.config/Code/User"
//!   cargo run -p quarter-compat --example look

use std::path::Path;

use quarter_compat::{ProjectSetup, UserSetup, find_user_setups, theme};

fn person(u: &UserSetup) {
    println!(
        "{}: theme {:?}, font {:?} {:?}, {:?}, keys {:?}",
        u.name,
        u.theme,
        u.font_family,
        u.font_size,
        u.preset(),
        u.keymap
    );
    println!("  theme file {:?}", u.theme.as_deref().and_then(|t| u.theme_file(t)));
    u.recent.iter().for_each(|r| println!("  recent: {}", r.display()));
    u.notes.iter().for_each(|n| println!("  note: {n}"));
}

fn main() {
    let Some(path) = std::env::args_os().nth(1) else {
        find_user_setups().iter().for_each(person);
        return;
    };
    let path = Path::new(&path);
    if let Ok(u) = UserSetup::load(path) {
        return person(&u);
    }
    if path.extension().is_some_and(|e| e == "json") {
        match theme::load(path) {
            Ok(t) => println!("{t:#?}"),
            Err(e) => println!("{e}"),
        }
        return;
    }
    let p = ProjectSetup::load(path);
    for t in &p.tasks {
        println!("{:?} {:?} {:?}\n    {}\n    in {}", t.source, t.group, t.name, t.command, t.cwd.display());
        if !t.depends_on.is_empty() {
            println!("    after {:?}", t.depends_on);
        }
        t.warning.iter().for_each(|w| println!("    warning: {w}"));
    }
    for l in &p.launches {
        println!("launch {:?} ({}): {:?}", l.name, l.kind, l.command());
    }
    println!("excluded: {:?}", p.excluded());
    println!("for a .c file: {:?}", p.editor(Path::new("main.c"), "c"));
    p.notes.iter().for_each(|n| println!("note: {n}"));
}

//! A wrong or a missing argument is answered with one line that says what is wrong and the usage of that command, and `--help` after a command
//! shows that command alone. The whole help pushed the answer out of a terminal that shows only the end.

use std::process::Command;

fn said(words: &[&str]) -> (Option<i32>, String, String) {
    let folder = std::env::temp_dir().join(format!("kernel-short-help-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(words).current_dir(&folder).output().unwrap();
    (o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

/// The commands that the whole help names, each once.
fn commands() -> Vec<String> {
    let (code, whole, err) = said(&["--help"]);
    assert!(code == Some(0) && err.is_empty(), "{code:?} {err}");
    let mut all: Vec<String> = whole.lines().filter(|l| l.starts_with("  ") && !l.starts_with("   ")).filter_map(|l| l.split_whitespace().next()).map(String::from).collect();
    all.sort();
    all.dedup();
    assert!(all.len() > 100, "{all:?}");
    all
}

#[test]
fn the_help_of_a_command_shows_that_command_only() {
    let all = commands();
    for c in &all {
        let (code, out, err) = said(&[c, "--help"]);
        assert!(code == Some(0) && err.is_empty(), "{c}: {code:?} {err}");
        assert!(out.contains("kernel-cli ") && out.contains(c.as_str()), "{c}: {out}");
        assert!(out.lines().count() < 40, "{c}: {out}");
        let other = out.lines().filter_map(|l| l.trim_start().trim_start_matches("usage: ").strip_prefix("kernel-cli ")).filter_map(|l| l.split_whitespace().next()).find(|w| w != c && all.iter().any(|a| a == w));
        assert_eq!(other, None, "{c}: {out}");
        assert_eq!(said(&["help", c]), (code, out, err), "{c}");
    }
}

#[test]
fn a_wrong_argument_is_named_with_the_usage_of_its_command() {
    // One of the commands that an agent has too, one with a usage of its own.
    for words in [&["search", "--txet", "main"][..], &["size", "a.elf", "--butget", "b"]] {
        let (code, out, err) = said(words);
        let wrong = words.iter().find(|w| w.starts_with("--")).unwrap();
        assert!(code == Some(2) && out.is_empty() && err.lines().next().unwrap().contains(wrong), "{words:?}: {code:?} {out} {err}");
        assert!(err.contains(&format!("kernel-cli {}", words[0])) && err.lines().count() < 40, "{words:?}: {err}");
    }
    // A word that is missing.
    let (code, out, err) = said(&["search"]);
    assert!(code == Some(2) && out.is_empty() && err.starts_with("kernel-cli: search: \"text\" is needed\n\nkernel-cli search "), "{code:?} {out} {err}");
    let (code, out, err) = said(&["szie", "a.elf"]);
    assert!(code == Some(2) && out.is_empty() && err.lines().count() == 1 && err.contains("szie") && err.contains("kernel-cli --help"), "{code:?} {out} {err}");
}

//! The guide says what is true: every link has its file, every command that it shows exists, and the version that is
//! being made has its part in the changelog.

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn pages() -> Vec<(String, PathBuf, String)> {
    let dir = root().join("docs/guide");
    let mut v: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "md")).collect();
    v.push(root().join("CHANGELOG.md"));
    v.into_iter().map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), p.parent().unwrap().to_path_buf(), fs::read_to_string(&p).unwrap())).collect()
}

#[test]
fn every_link_has_its_file() {
    for (name, dir, text) in pages() {
        for link in text.split("](").skip(1).filter_map(|x| x.split(')').next()) {
            let file = link.split('#').next().unwrap_or("");
            assert!(link.starts_with("http") || file.is_empty() || dir.join(file).exists(), "{name}: no file {link}");
        }
        assert!(!text.contains('\u{2014}'), "{name}: an em dash");
    }
}

#[test]
fn every_command_exists() {
    let known: Vec<&str> = kernel::api::COMMANDS.iter().map(|c| c.name).chain(["mcp", "pin-config", "size", "gate", "memory", "stack", "loop-timing", "battery", "flash-wear", "tasks", "config-diff", "same-build", "coverage", "reset-cause", "limits", "link-check", "clocks", "fixed-point", "pwm-check", "rollback", "trace", "hexview", "complexity", "analyse", "rule-class", "deviations", "secrets", "field-triage", "migrate", "lib-versions", "definition", "references", "find-function", "rename-symbol", "quick-fix", "include-check", "cubemx", "fault-handler", "fault-record", "heap", "bench", "hot", "memory-faults", "ports", "serial", "plot", "registers", "read-memory", "peripheral", "crash-blobs", "math-cost", "part-check", "errata", "microros", "sdk-diff", "soup", "release-notes", "hsi", "design-doc", "driver", "status-report", "diff-review", "standard", "host-tests", "agent-changes", "agent-proof", "sbom", "pins", "overview", "irq-review", "sleep-check", "boards", "jira", "reset-halt", "semihost", "rtos-threads", "rtt", "swo", "flash-image", "chip-debug", "probes", "build", "upload", "irq-latency", "soak", "task-flow", "remote", "container-build", "toolbox", "init-code", "esp-panic", "--help", "agent-copy", "branch", "build-twice", "commit", "compare", "crash", "config-why", "conflicts", "decode", "emulate", "fleet", "impact", "in-service", "mocks", "name-log", "packets", "problems", "risks", "rtos", "run", "safe-run", "safe-state", "secure-image", "shared", "sign-image", "signed-check", "sniff", "spec-test", "state-machine", "support", "take-back", "unit-tests", "variants", "can-signals"]).collect();
    for (name, _, text) in pages() {
        for c in text.split("kernel-cli ").skip(1) {
            let c: String = c.chars().take_while(|c| c.is_ascii_lowercase() || *c == '-').collect();
            assert!(c.is_empty() || known.contains(&c.as_str()), "{name}: kernel-cli has no {c}");
        }
    }
}


/// Kernel asks GitHub or GitLab when a trusted folder opens, also at a start. The page said that nothing goes out by itself.
#[test]
fn the_privacy_page_names_what_kernel_asks_by_itself() {
    let text = fs::read_to_string(root().join("docs/guide/privacy.md")).unwrap();
    let network = text.split_once("## What uses the network").unwrap().1;
    let first = network.trim().lines().next().unwrap();
    for word in ["with one exception", "When a folder that you trusted is open", "`gh` or `glab`", "at a start that opens the last folder"] {
        assert!(first.contains(word), "{word}: {first}");
    }
}

#[test]
fn this_version_is_in_the_changelog() {
    // Each app has a version and a changelog of its own (apps/kernel/CHANGELOG.md), as crates/kit checks for every app.
    let text = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("CHANGELOG.md")).unwrap();
    let first = text.lines().find(|l| l.starts_with("## ")).unwrap();
    assert!(first.starts_with(&format!("## {} ", env!("CARGO_PKG_VERSION"))), "the newest part of the changelog is \"{first}\", and this is {}", env!("CARGO_PKG_VERSION"));
}

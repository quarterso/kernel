//! A program that ends with a large exit code has not crashed.

mod common;

use common::{Folder, GO_ON, cc, compile, needs};
use quarter_cdev::memory::{MemTool, Program, check, sanitizer_flags};

/// `return -1` from main ends the program with 255: exit hands on only the lowest 8 bits of the number
/// (POSIX, exit: "status & 0377", https://pubs.opengroup.org/onlinepubs/9699919799/functions/exit.html).
/// No signal ended it and it touched no memory, so the report is a clean one.
#[test]
fn minus_one_from_main_is_not_a_crash() {
    if !needs(&[cc()]) {
        return;
    }
    for (tool, flags) in [(MemTool::Valgrind, &["-g"][..]), (MemTool::Sanitizers, sanitizer_flags())] {
        let folder = Folder::new();
        if !tool.available(&folder.0) {
            println!("skipped: {tool:?} is not here");
            continue;
        }
        if cfg!(windows) && tool == MemTool::Sanitizers && cc() == "gcc" {
            println!("skipped: gcc on Windows comes without the sanitizers");
            continue;
        }
        let path = compile(&folder, "minus_one.c", cc(), flags);
        let program = Program { path, cwd: folder.0.clone(), ..Program::default() };
        let report = check(&program, tool, &GO_ON, |_| {});
        assert!(report.ran, "{tool:?}: {}", report.summary);
        // Windows hands on the whole number.
        assert_eq!(report.code, Some(if cfg!(windows) { -1 } else { 255 }), "{tool:?}");
        assert!(report.findings.is_empty(), "{tool:?}: {:?}", report.findings);
        assert!(report.clean && !report.summary.contains("crashed"), "{tool:?}: {}", report.summary);
    }
}

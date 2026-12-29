//! Rows 4, 5 and 6 in the window, on a real cross-compiled tree that we did not write: Raspberry Pi's pico-examples (0d62f75b)
//! with its CMake database for arm-none-eabi-gcc and a Cortex-M0+ (board pico), and the pico-sdk 2.3.1 beside it. Both are
//! read only. Every answer is checked against grep over the files, worked out apart from Kernel and clangd.
//! The tree is on the test computer only, in a room that shows it to one job:
//!   lt.sh real-fw "-p kernel-ui --bin kernel real_tree -- --ignored --nocapture" $KERNEL_REAL_FW
//! Without the tree these tests fail. They are ignored by default so that other runs do not need it.
//! Driven: the window opened on the folder, a file opened as from the list, the calls that F12, Shift+F12, Shift+F6 and the
//! fix key end in, the box of the new name, the list of fixes, the finder with `@`. Not driven: the pixels.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use quarter_code::Pos;
use quarter_lsp::Severity;

use crate::editor::Editor;
use crate::filejobs::hands::*;
use crate::rows4::aloud;
use crate::state::{Dialog, Kernel};

/// Set KERNEL_REAL_FW when the tests are built, to the folder that holds the two trees.
const FW: &str = match option_env!("KERNEL_REAL_FW") {
    Some(folder) => folder,
    None => "real-fw",
};

fn sh(line: &str) -> String {
    let out = std::process::Command::new("sh").arg("-c").arg(line).output().expect("sh runs");
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Runs the window's own work until `until` holds, for at most this many seconds.
fn wait(cx: &mut VisualTestContext, seconds: u32, until: impl Fn(&mut VisualTestContext) -> bool) -> bool {
    cx.executor().allow_parking();
    for _ in 0..seconds * 10 {
        cx.run_until_parked();
        if until(cx) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn front(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Entity<Editor> {
    k.read_with(cx, |k, _| k.editor().cloned().expect("a file is open in front"))
}

fn open_file(k: &Entity<Kernel>, cx: &mut VisualTestContext, path: &Path) -> Entity<Editor> {
    k.update_in(cx, |k, w, cx| k.open_file(path, w, cx));
    cx.run_until_parked();
    let e = front(k, cx);
    assert_eq!(e.read_with(cx, |e, _| e.path.clone()), path, "the file in front");
    e
}

/// Where `needle` is, as the editor counts: line and column from 0. The files are ASCII.
fn spot(text: &str, needle: &str, more: usize) -> Pos {
    let at = text.find(needle).unwrap_or_else(|| panic!("the text has no {needle:?}")) + more;
    Pos { line: text[..at].matches('\n').count(), col: at - text[..at].rfind('\n').map_or(0, |i| i + 1) }
}

fn said(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> (String, String) {
    k.read_with(cx, |k, _| k.notice.as_ref().map(|n| (n.text.clone(), n.detail.clone().unwrap_or_default())).unwrap_or_default())
}

fn log(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Vec<String> {
    k.read_with(cx, |k, _| k.log.iter().map(|l| l.text.clone()).collect())
}

/// grep's word matches of `name`, as the window lists them: path from `root` and line from 1. C files that the database does
/// not build (examples for other boards) are left out: no compiler reads them, so nobody can know their names.
fn uses_by_grep(root: &Path, database: &Path, name: &str) -> Vec<(String, u64)> {
    let db: serde_json::Value = serde_json::from_slice(&std::fs::read(database).expect("the database")).expect("the database reads");
    let built: std::collections::BTreeSet<PathBuf> = db.as_array().into_iter().flatten().filter_map(|e| e["file"].as_str()).map(|f| real(Path::new(f))).collect();
    let mut out = vec![];
    for line in sh(&format!("grep -rnow {name} '{}' --include=*.c --include=*.h", root.display())).lines() {
        let mut parts = line.splitn(3, ':');
        let (Some(file), Some(Ok(n))) = (parts.next(), parts.next().map(str::parse::<u64>)) else { continue };
        let path = Path::new(file);
        if path.extension().is_some_and(|e| e == "c") && !built.contains(&real(path)) {
            continue;
        }
        out.push((path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned(), n));
    }
    out.sort();
    out
}

fn errors(e: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<String> {
    e.read_with(cx, |e, _| e.squiggles.iter().filter(|s| s.severity == Severity::Error).map(|s| format!("{}:{} {}", s.range.start.line + 1, s.range.start.col + 1, s.text)).collect())
}

/// Waits for clangd to have sent its list of problems for the file.
fn looked_at(k: &Entity<Kernel>, cx: &mut VisualTestContext, path: &Path) -> bool {
    let p = path.to_path_buf();
    wait(cx, 240, |cx| k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|x| x.servers.heard.contains(&p))))
}

/// The search panel's rows, as path and line.
fn rows(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Vec<(String, u64)> {
    let mut v = k.read_with(cx, |k, _| k.search.as_ref().map(|s| s.hits.iter().map(|h| (h.path.clone(), h.line)).collect::<Vec<_>>()).unwrap_or_default());
    v.sort();
    v
}

/// Rows 4, 5 and 6 on the real tree, read only. blink/blink.c opens with no errors: newlib's headers and the board's macros
/// come from the compiler the database names. F12 on gpio_put lands in the SDK's header at the line grep finds, F12 on
/// PICO_DEFAULT_LED_PIN at the board header's #define; Shift+F12 on pico_set_led lists the 9 places grep finds in the files the
/// database builds; `@pico_set` goes to the function. Rename is asked and refused, because the tree can only be read: nothing
/// changes, not even the open file, and the window says which file it could not write.
#[gpui::test]
#[ignore = "needs the pico tree: see the top of this file"]
fn real_tree_window_follows_names_and_will_not_rename_a_tree_that_can_only_be_read(cx: &mut TestAppContext) {
    let examples = PathBuf::from(FW).join("pico-examples");
    let sdk = PathBuf::from(FW).join("pico-sdk");
    let database = examples.join("build/compile_commands.json");
    assert!(database.is_file() && sdk.join("src").is_dir(), "the tree is not here: {FW}");
    let blink = examples.join("blink/blink.c");
    let text = std::fs::read_to_string(&blink).unwrap();
    let (k, cx) = open(cx, &examples);
    let e = open_file(&k, cx, &blink);
    assert!(looked_at(&k, cx, &blink), "clangd never sent the problems of blink.c; the window said {:?}", log(&k, cx));
    let named = k.read_with(cx, |k, _| k.project.as_ref().map(|p| p.servers.names()).unwrap_or_default());
    aloud(&format!("servers {named:?}; problems of blink.c in the window: {:?}", e.read_with(cx, |e, _| e.squiggles.iter().map(|s| format!("{}:{} {:?} {}", s.range.start.line + 1, s.range.start.col + 1, s.severity, s.text)).collect::<Vec<_>>())));
    // Row 6: the headers and macros are the target's. The red line before the fix: 'assert.h' file not found.
    assert_eq!(errors(&e, cx), Vec::<String>::new(), "blink.c has errors in the window");
    // And clangd's list did reach the editor: no errors would also be what an editor shows that never got a list. clangd 21
    // warns that stdlib.h is not used directly, and that warning is drawn.
    let drawn = e.read_with(cx, |e, _| e.squiggles.iter().map(|s| s.text.clone()).collect::<Vec<_>>());
    assert!(drawn.iter().any(|t| t.contains("stdlib.h")), "no problem of blink.c reached the editor: {drawn:?}");

    // Row 4: F12 on gpio_put.
    let grep = sh(&format!("grep -rn -E '^static inline void gpio_put\\(' '{}/src' --include=*.h", sdk.display()));
    let mut parts = grep.splitn(3, ':');
    let (header, line) = (PathBuf::from(parts.next().unwrap_or("")), parts.next().and_then(|n| n.parse::<usize>().ok()).expect("grep finds gpio_put once"));
    assert_eq!(grep.lines().count(), 1, "{grep}");
    let at = spot(&text, "gpio_put(PICO_DEFAULT_LED_PIN", 2);
    e.update(cx, |e, cx| e.go_to(at.line, at.col, cx));
    k.update_in(cx, |k, w, cx| k.define(&e, at, w, cx));
    assert!(wait(cx, 60, |cx| k.read_with(cx, |k, cx| k.editor().is_some_and(|x| x.read(cx).path != blink))), "F12 went nowhere; the window said {:?}", log(&k, cx));
    let went = front(&k, cx);
    let (path, cursor) = went.read_with(cx, |x, _| (x.path.clone(), x.cursor()));
    assert_eq!((real(&path), cursor.line + 1), (real(&header), line), "F12 on gpio_put; grep says {grep}");
    aloud(&format!("RAN F12 on gpio_put: {}:{}", path.display(), cursor.line + 1));

    // F12 on the board's macro.
    let board = sdk.join("src/boards/include/boards/pico.h");
    let defined = sh(&format!("grep -n -E '^#define PICO_DEFAULT_LED_PIN ' '{}'", board.display()));
    let line: usize = defined.split(':').next().and_then(|n| n.parse().ok()).expect("the board header defines the pin");
    let e = open_file(&k, cx, &blink);
    let at = spot(&text, "gpio_put(PICO_DEFAULT_LED_PIN", 11);
    k.update_in(cx, |k, w, cx| k.define(&e, at, w, cx));
    assert!(wait(cx, 60, |cx| k.read_with(cx, |k, cx| k.editor().is_some_and(|x| x.read(cx).path != blink))), "F12 on the macro went nowhere; the window said {:?}", log(&k, cx));
    let went = front(&k, cx);
    let (path, cursor) = went.read_with(cx, |x, _| (x.path.clone(), x.cursor()));
    assert_eq!((real(&path), cursor.line + 1), (real(&board), line), "F12 on PICO_DEFAULT_LED_PIN; grep says {defined}");

    // Shift+F12 on pico_set_led, once the tree is indexed: ask until the list is grep's, for at most five minutes.
    let want = uses_by_grep(&examples, &database, "pico_set_led");
    let e = open_file(&k, cx, &blink);
    let at = spot(&text, "pico_set_led(true)", 2);
    let mut got = vec![];
    for _ in 0..30 {
        k.update_in(cx, |k, w, cx| k.references(&e, at, w, cx));
        wait(cx, 10, |cx| rows(&k, cx) == want);
        got = rows(&k, cx);
        if got == want {
            break;
        }
    }
    assert_eq!(got, want, "Shift+F12 on pico_set_led against grep");
    aloud(&format!("RAN Shift+F12 on pico_set_led: {} places, as grep: {got:?}", got.len()));

    // Go to a function: `@pico_set` and Enter.
    let e = open_file(&k, cx, &blink);
    let defined = sh(&format!("grep -n -E '^void pico_set_led\\(' '{}'", blink.display()));
    let line: usize = defined.split(':').next().and_then(|n| n.parse().ok()).expect("grep finds the function");
    assert!(wait(cx, 30, |cx| e.read_with(cx, |e, _| e.symbols.iter().any(|s| s.name == "pico_set_led"))), "the outline of blink.c was not found");
    e.update(cx, |e, cx| e.go_to(0, 0, cx));
    k.update_in(cx, |k, w, cx| k.open_finder("@pico_set", w, cx));
    let found = k.read_with(cx, |k, _| k.finder.as_ref().map(|f| f.rows.clone()).unwrap_or_default());
    assert!(matches!(&found[..], [crate::workspace::Found::Symbol { name, line: l }] if name == "pico_set_led" && *l + 1 == line), "the finder found {} rows", found.len());
    k.update_in(cx, |k, w, cx| k.choose(found.first().cloned(), w, cx));
    assert_eq!(e.read_with(cx, |e, _| e.cursor().line + 1), line, "the cursor went to the function; grep says {defined}");

    // Row 5 on the tree that can only be read: Shift+F6, the new name, Enter. Nothing changes and it is said why.
    e.update(cx, |e, cx| e.go_to(at.line, at.col, cx));
    k.update_in(cx, |k, w, cx| k.run_command("edit.rename", w, cx));
    let input = k.read_with(cx, |k, _| match &k.dialog {
        Some(Dialog::Rename { input, .. }) => Some(input.clone()),
        _ => None,
    });
    let input = input.unwrap_or_else(|| panic!("Shift+F6 asked for no new name; the window said {:?}", log(&k, cx)));
    input.update(cx, |i, cx| i.set_by_automation("pico_led_set", cx));
    k.update(cx, |k, cx| k.rename_now(cx));
    assert!(wait(cx, 120, |cx| k.read_with(cx, |k, _| k.dialog.is_none())), "the rename never ended");
    let (words, why) = said(&k, cx);
    aloud(&format!("rename on the read-only tree: {words} {why}"));
    assert_eq!(words, "Nothing was changed.", "{why}");
    assert!(why.contains("can only be read"), "{why}");
    assert_eq!(e.read_with(cx, |e, _| e.buffer.text()), text, "the open file was changed");
    assert!(!e.read_with(cx, |e, _| e.is_dirty()), "the open file is left with changes");
    assert_eq!(std::fs::read_to_string(&blink).unwrap(), text);
}

/// Row 5 where it may write: a copy of blink in the temporary folder, with a database of its own made from the real entry of
/// blink.c. broken.c is blink.c with one call misspelled, gpio_putt. The window shows the error on it, the fix key lists a fix,
/// and the fix makes the file exactly blink.c again, saved. Then Shift+F6 renames pico_set_led in both files on the disk, and grep
/// finds the old name nowhere and the new name as often as the old one was there.
#[gpui::test]
#[ignore = "needs the pico tree: see the top of this file"]
fn real_tree_window_fixes_a_planted_mistake_and_renames_in_a_copy(cx: &mut TestAppContext) {
    let examples = PathBuf::from(FW).join("pico-examples");
    let database = examples.join("build/compile_commands.json");
    assert!(database.is_file(), "the tree is not here: {FW}");
    let blink = examples.join("blink/blink.c");
    let original = std::fs::read_to_string(&blink).unwrap();
    let typo = original.replacen("gpio_put(PICO_DEFAULT_LED_PIN", "gpio_putt(PICO_DEFAULT_LED_PIN", 1);
    assert_ne!(typo, original, "the mistake is planted");
    let base = std::env::temp_dir().join(format!("kernel-ui-real-fw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let copy = base.join("blink-copy");
    std::fs::create_dir_all(copy.join("build")).unwrap();
    let db: serde_json::Value = serde_json::from_slice(&std::fs::read(&database).unwrap()).unwrap();
    let entry = db.as_array().into_iter().flatten().find(|e| e["file"].as_str() == Some(&*blink.to_string_lossy())).cloned().expect("blink.c is in the database");
    let mut entries = vec![];
    for (name, body) in [("blink.c", &original), ("broken.c", &typo)] {
        let file = copy.join(name);
        std::fs::write(&file, body).unwrap();
        let mut e = entry.clone();
        let (old, new) = (blink.to_string_lossy().into_owned(), file.to_string_lossy().into_owned());
        e["file"] = serde_json::Value::String(new.clone());
        if let Some(c) = e["command"].as_str() {
            e["command"] = serde_json::Value::String(c.replace(&old, &new));
        }
        entries.push(e);
    }
    std::fs::write(copy.join("build/compile_commands.json"), serde_json::to_string(&entries).unwrap()).unwrap();

    let (k, cx) = open(cx, &copy);
    let broken = copy.join("broken.c");
    let e = open_file(&k, cx, &broken);
    assert!(looked_at(&k, cx, &broken), "clangd never sent the problems of broken.c; the window said {:?}", log(&k, cx));
    let at = spot(&typo, "gpio_putt(", 0);
    let shown = errors(&e, cx);
    aloud(&format!("problems of broken.c in the window: {shown:?}"));
    assert!(shown.iter().any(|s| s.starts_with(&format!("{}:{} ", at.line + 1, at.col + 1)) && s.contains("gpio_putt")), "no error on the misspelled call: {shown:?}");
    // The fix key on the misspelled call.
    e.update(cx, |e, cx| e.go_to(at.line, at.col + 2, cx));
    k.update_in(cx, |k, w, cx| k.run_command("edit.fix", w, cx));
    assert!(wait(cx, 60, |cx| k.read_with(cx, |k, _| matches!(k.dialog, Some(Dialog::Fixes { .. })))), "no list of fixes; the window said {:?}", log(&k, cx));
    let titles = k.read_with(cx, |k, _| match &k.dialog {
        Some(Dialog::Fixes { all, .. }) => all.iter().map(|a| a.title.clone()).collect::<Vec<_>>(),
        _ => vec![],
    });
    aloud(&format!("fixes offered: {titles:?}"));
    // The fix says what it does. clang's own words for it are "'gpio_put' declared here".
    let pick = titles.iter().position(|t| t == "Change gpio_putt to gpio_put").unwrap_or_else(|| panic!("no fix says it changes gpio_putt to gpio_put: {titles:?}"));
    k.update(cx, |k, cx| k.fix_now(pick, cx));
    assert!(wait(cx, 60, |cx| e.read_with(cx, |e, _| e.buffer.text() == original)), "the fix did not give back blink.c: {:?}", e.read_with(cx, |e, _| e.buffer.text()));
    assert!(wait(cx, 10, |_| std::fs::read_to_string(&broken).is_ok_and(|t| t == original)), "the fixed file was not saved");

    // Shift+F6 in the copy, against grep before and after.
    let files = [copy.join("blink.c"), broken.clone()];
    let count = |name: &str| files.iter().map(|f| sh(&format!("grep -ow {name} '{}' | wc -l", f.display())).trim().parse::<usize>().unwrap_or(0)).sum::<usize>();
    let before = count("pico_set_led");
    assert!(wait(cx, 60, |cx| e.read_with(cx, |e, _| !e.squiggles.iter().any(|s| s.text.contains("gpio_putt")))), "the error stayed after the fix");
    let at = spot(&original, "pico_set_led(true)", 2);
    // The other file has to be in the index first. Shift+F12 says when it is: grep's places in both files.
    let want = uses_by_grep(&copy, &copy.join("build/compile_commands.json"), "pico_set_led");
    let mut got = vec![];
    for _ in 0..30 {
        k.update_in(cx, |k, w, cx| k.references(&e, at, w, cx));
        wait(cx, 10, |cx| rows(&k, cx) == want);
        got = rows(&k, cx);
        if got == want {
            break;
        }
    }
    assert_eq!(got, want, "Shift+F12 in the copy against grep");
    let e = open_file(&k, cx, &broken);
    e.update(cx, |e, cx| e.go_to(at.line, at.col, cx));
    k.update_in(cx, |k, w, cx| k.run_command("edit.rename", w, cx));
    let input = k.read_with(cx, |k, _| match &k.dialog {
        Some(Dialog::Rename { input, .. }) => Some(input.clone()),
        _ => None,
    });
    let input = input.unwrap_or_else(|| panic!("Shift+F6 asked for no new name; the window said {:?}", log(&k, cx)));
    input.update(cx, |i, cx| i.set_by_automation("pico_led_set", cx));
    k.update(cx, |k, cx| k.rename_now(cx));
    assert!(wait(cx, 120, |cx| k.read_with(cx, |k, _| k.dialog.is_none())), "the rename never ended");
    let renamed = wait(cx, 10, |_| count("pico_set_led") == 0);
    let (words, why) = said(&k, cx);
    aloud(&format!("rename in the copy: {:?}; {words} {why}", log(&k, cx).last()));
    assert!(renamed, "the old name is still there {} times", count("pico_set_led"));
    assert_eq!(count("pico_led_set"), before, "the new name is there as often as the old one was");
    assert!(before > 0);
    let _ = std::fs::remove_dir_all(&base);
}

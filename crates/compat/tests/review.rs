//! What a program really gets when a shell runs the lines made here.

mod common;

use common::Dir;
use quarter_compat::{Os, Task};

/// Not a test of its own: run as a program by the tests below, it prints the words it was given.
#[test]
fn words_i_was_given() {
    if std::env::var_os("SHOW_WORDS").is_some() {
        let words: Vec<String> = std::env::args().skip(3).collect();
        println!("<<{}>>", serde_json::to_string(&words).unwrap());
    }
}

/// Runs the task as the README says, and gives the words its program printed.
fn run(t: &Task) -> Vec<String> {
    let mut c;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c = std::process::Command::new("cmd.exe");
        c.raw_arg(format!("/S /C \"{}\"", t.command));
    }
    #[cfg(not(windows))]
    {
        c = std::process::Command::new("sh");
        c.args(["-c", &t.command]);
    }
    let out = c.current_dir(&t.cwd).env("SHOW_WORDS", "1").env("MINE", "expanded").output().unwrap();
    let (text, err) = (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned());
    let json = text.split("<<").nth(1).and_then(|s| s.split(">>").next().map(str::to_string));
    serde_json::from_str(&json.unwrap_or_else(|| panic!("{}\n{text}\n{err}", t.command))).unwrap()
}

const WORDS: [&str; 16] = [
    "plain", "two words", "a&b", "a & b", "say \"hi\"", "x \"a & b\" y", "one\" quote", "after & it", "a|b>c<d", "(a)", "100%", "%MINE%",
    "\"%MINE%\"", "a^b", "C:\\my dir\\", "a\\\" ^& echo no",
];

fn task(json: serde_json::Value) -> (Dir, Task) {
    let d = Dir::new(&[(".vscode/tasks.json", &serde_json::json!({ "tasks": [json] }).to_string())]);
    let p = d.load(Os::current());
    let t = p.tasks.first().unwrap_or_else(|| panic!("{:?}", p.notes)).clone();
    (d, t)
}

fn me() -> String {
    std::env::current_exe().unwrap().to_string_lossy().into_owned()
}

#[test]
fn a_process_gets_its_words_as_they_are() {
    let args = [&["words_i_was_given", "--nocapture"], &WORDS[..]].concat();
    let (_d, t) = task(serde_json::json!({"label": "t", "type": "process", "command": me(), "args": args}));
    assert_eq!(run(&t), WORDS, "{}", t.command);
}

#[test]
fn an_open_file_with_odd_signs_in_its_name_is_one_word() {
    let args = serde_json::json!(["words_i_was_given", "--nocapture", "${file}", "x\"${fileBasename}\"", "end & of it"]);
    for kind in ["process", "shell"] {
        let (d, t) = task(serde_json::json!({"label": "t", "type": kind, "command": me(), "args": args}));
        let file = d.0.join("R&D (1) ^x/a & b.c");
        let f = t.for_file(&file, &d.0);
        let got = run(&f);
        assert_eq!(got[0], file.to_string_lossy(), "{}", f.command);
        assert_eq!(got[1], if kind == "process" { "x\"a & b.c\"" } else { "xa & b.c" }, "{}", f.command);
        assert_eq!(got[2], "end & of it", "{}", f.command);
    }
}

/// `cmd /d /c` is what VS Code's own documentation suggests for Windows.
#[cfg(windows)]
#[test]
fn a_task_that_names_its_shell() {
    let line = format!("\"{}\" words_i_was_given --nocapture \"a & b\" c", me());
    for shell in [
        serde_json::json!({"executable": "cmd.exe", "args": ["/d", "/c"]}),
        serde_json::json!({"executable": "cmd.exe", "args": ["/d", "/s", "/c"]}),
    ] {
        let (_d, t) = task(serde_json::json!({"label": "t", "command": line, "options": {"shell": shell}}));
        assert_eq!(run(&t), ["a & b", "c"], "{}", t.command);
    }
    let shell = serde_json::json!({"executable": "powershell.exe"});
    let (_d, t) = task(serde_json::json!({"label": "t", "command": format!("& {line}"), "options": {"shell": shell}}));
    assert_eq!(run(&t), ["a & b", "c"], "{}", t.command);
}

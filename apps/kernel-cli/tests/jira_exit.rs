//! Row 110 through the program: a CSV made as Jira writes it, with two columns of one name for labels and comments, a
//! description over several lines with quotes, and one finished ticket.

use std::process::Command;

const EXPORT: &str = "Issue key,Summary,Issue Type,Status,Priority,Resolution,Labels,Labels,Description,Comment,Comment\nFW-12,\"UART drops bytes at 1,5 Mbaud\",Bug,To Do,High,,uart,dma,\"Seen on rev B.\nThe log says \"\"overrun\"\".\",first note,second note\nFW-7,Add a watchdog,Task,Done,Low,Done,,,,,\n";

#[test]
fn row_110_a_ticket_is_picked_as_the_task() {
    let d = std::env::temp_dir().join(format!("kernel-jira-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("jira.csv"), EXPORT).unwrap();
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).current_dir(&d).arg("jira").args(args).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    let (code, out) = run(&["jira.csv"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.starts_with("1 of 2 tickets") && out.contains("FW-12\tTo Do\tHigh\tUART drops bytes at 1,5 Mbaud") && !out.contains("FW-7"), "{out}");
    assert!(run(&["jira.csv", "--all"]).1.contains("FW-7"));
    let (code, out) = run(&["jira.csv", "--issue", "fw-12", "--out", "task.md"]);
    assert_eq!(code, 0, "{out}");
    let task = std::fs::read_to_string(d.join("task.md")).unwrap();
    assert_eq!(task, "# FW-12: UART drops bytes at 1,5 Mbaud\n\nType: Bug, Priority: High, Status: To Do\nLabels: uart, dma\n\n## Description\n\nSeen on rev B.\nThe log says \"overrun\".\n\n## Comments\n\nfirst note\n\nsecond note\n");
    // The task file is never written over, and a ticket that is not there is not another one.
    assert_eq!(run(&["jira.csv", "--issue", "FW-12", "--out", "task.md"]).0, 2);
    assert_eq!(run(&["jira.csv", "--issue", "FW-1"]).0, 2);
    // Cut inside the last row, or inside a quoted cell: refused.
    for (name, text) in [("cut.csv", &EXPORT[..EXPORT.len() - 1]), ("quote.csv", "Issue key,Summary\nFW-1,\"half\n"), ("short.csv", "Issue key,Summary,Status\nFW-1,x\n"), ("twice.csv", "Issue key,Summary,Status,Status\nFW-1,x,a,b\n")] {
        std::fs::write(d.join(name), text).unwrap();
        let (code, out) = run(&[name]);
        assert_eq!(code, 2, "{name}: {out}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

//! Rows 44 and 46. A program on this computer, stopped by gdb. What it must show is known from the source and the x86-64
//! calling convention: at the first instruction's breakpoint in `stop_here(0x11, 0x22)` the arguments are in rdi and rsi;
//! `blob` holds the bytes written below.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, host_elf, run};
use std::process::{Command, Stdio};

const C: &str = "unsigned char blob[20] = {'K','e','r','n',0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,255};\n__attribute__((noinline)) long stop_here(long a, long b) { return a + b + blob[0]; }\nint main(int n, char **v) { return n > 2 ? stop_here(v[1][0], v[2][0]) == 0 : stop_here(0x11, 0x22) == 0; }\n";

#[test]
fn registers_and_memory_of_a_stopped_program() {
    if !host_elf() {
        return;
    }
    let p = Project::new("target", &[("t.c", C)]);
    run("gcc", &["-g", "-O1", "-no-pie", "t.c", "-o", "t"], &p.root);
    assert_eq!(p.cli(&["registers", "t", "--break", "stop_here"]).0, 2, "not trusted");
    p.trust();
    let (code, out) = p.cli(&["registers", "t", "--break", "stop_here"]);
    assert_eq!(code, 0, "{out}");
    let value = |r: &str| out.lines().find(|l| l.split_whitespace().next() == Some(r)).and_then(|l| l.split_whitespace().nth(1)).unwrap_or("").to_string();
    assert_eq!((value("rdi").as_str(), value("rsi").as_str()), ("0x11", "0x22"), "{out}");
    // The program's own arguments reach it: '5' is 0x35 and '7' is 0x37.
    let (code, out) = p.cli(&["registers", "t", "--break", "stop_here", "--", "5", "7"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.lines().any(|l| l.starts_with("rdi") && l.contains("0x35")) && out.lines().any(|l| l.starts_with("rsi") && l.contains("0x37")), "{out}");
    let (code, out) = p.cli(&["read-memory", "t", "blob", "--length", "20", "--break", "stop_here"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("4b 65 72 6e 00 01 02 03 04 05 06 07 08 09 0a 0b  Kern............") && out.contains("0c 0d 0e ff"), "{out}");
    assert_eq!(p.cli(&["read-memory", "t", "0x1", "--length", "4", "--break", "stop_here"]).0, 5, "nothing is mapped there");
    assert_eq!(p.cli(&["registers", "t", "--break", "never_called_xyz"]).0, 5);
    assert_eq!(p.cli(&["read-memory", "t", "blob;shell id", "--length", "4", "--break", "main"]).0, 2);

    // A core file made by gdb itself.
    run("gdb", &["-nx", "-batch", "-ex", "break stop_here", "-ex", "run", "-ex", "generate-core-file core.t", "--args", "./t"], &p.root);
    let (code, out) = p.cli(&["registers", "t", "--core", "core.t"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.lines().any(|l| l.starts_with("rsi") && l.contains("0x22")), "{out}");
    let (code, out) = p.cli(&["read-memory", "t", "blob", "--length", "4", "--core", "core.t"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("4b 65 72 6e"), "{out}");

    // A GDB server, where this computer has one: it stands for a probe's server.
    if Command::new("gdbserver").arg("--version").output().is_ok() {
        let mut server = Command::new("gdbserver").args(["127.0.0.1:41917", "./t"]).current_dir(&p.root).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_secs(2));
        let (code, out) = p.cli(&["registers", "t", "--server", "127.0.0.1:41917"]);
        let _ = server.kill();
        let _ = server.wait();
        assert_eq!(code, 0, "{out}");
    } else {
        println!("gdbserver is not here: a server was not tried");
    }
}

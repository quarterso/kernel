//! Rows 63 (heap), 67 (time and profile), 60 (memory faults) and 29 to 31 (serial). The heap sums by hand: in a heap of
//! 1024 bytes at 0x1000, blocks of 100 at 0x1000, 200 at 0x1070 and 50 at 0x1140, then the 200 freed. High water 350.
//! Rounded to 8: 104 and 56 bytes stay, at 4096 and 4416. Free: 4200..4416 = 216 and 4472..5120 = 648, together 864,
//! largest 648, fragmentation 1 - 648/864 = 25 %.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, host_elf, run};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

const TRACE: &str = "op,address,size\nalloc,0x1000,100\nalloc,0x1070,200\nalloc,0x1140,50\nfree,0x1070,\n";

#[test]
fn heap_high_water_leaks_and_fragmentation() {
    let p = Project::new("heap", &[("t.csv", TRACE)]);
    let (code, out) = p.cli(&["heap", "t.csv", "--heap", "0x1000:1KiB"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("high water: 350 bytes in 3 blocks, at event 3") && out.contains("still allocated at the end: 150 bytes in 2 blocks") && out.contains("at the end: 864 bytes free, largest piece 648, fragmentation 25.0 %"), "{out}");
    assert_eq!(p.cli(&["heap", "t.csv", "--max-peak", "350"]).0, 0);
    assert_eq!(p.cli(&["heap", "t.csv", "--max-peak", "349"]).0, 3);
    assert_eq!(p.cli(&["heap", "t.csv", "--heap", "0x1000:1KiB", "--min-largest-free", "649"]).0, 3);
    assert_eq!(p.cli(&["heap", "t.csv", "--min-largest-free", "8"]).0, 5);
    assert_eq!(p.cli(&["heap", "t.csv", "--heap", "0x1000:256"]).0, 5, "a block outside the heap");
    // Neither at the high water (600 bytes, largest piece 424) nor at the end (all 1024) is it as tight as with three small
    // blocks at 256, 512 and 768: gaps of 256, 240, 240 and 240.
    p.put("mid.csv", "op,address,size\nalloc,0x1000,600\nfree,0x1000,\nalloc,0x1100,16\nalloc,0x1200,16\nalloc,0x1300,16\nfree,0x1100,\nfree,0x1200,\nfree,0x1300,\n");
    let (code, out) = p.cli(&["heap", "mid.csv", "--heap", "0x1000:1KiB", "--min-largest-free", "300"]);
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("after event 5 the largest free piece is 256 bytes, under 300"), "{out}");
    assert_eq!(p.cli(&["heap", "mid.csv", "--heap", "0x1000:1KiB", "--min-largest-free", "256"]).0, 0);
    for (text, want) in [(format!("{TRACE}free,0x1070,\n"), 3), (format!("{TRACE}fail,,4096\n"), 3), (TRACE.trim_end().to_string(), 5), ("op,address,size\n".into(), 5), ("= Start\n@ a:[0x1] + 0x10 0x8\n".into(), 5)] {
        p.put("x.csv", &text);
        assert_eq!(p.cli(&["heap", "x.csv"]).0, want, "{text}");
    }
    if !host_elf() {
        return;
    }
    // glibc's own trace of a real program: 100 + 200 live at most, 100 + 50 left.
    p.put("m.c", "#include <mcheck.h>\n#include <stdlib.h>\nvoid *volatile a, *volatile b, *volatile c;\nint main(void) { mtrace(); a = malloc(100); b = malloc(200); free(b); c = malloc(50); muntrace(); return 0; }\n");
    run("gcc", &["-g", "m.c", "-o", "m"], &p.root);
    let st = Command::new(p.root.join("m")).env("MALLOC_TRACE", p.root.join("m.trace")).env("LD_PRELOAD", "libc_malloc_debug.so.0").status().unwrap();
    assert!(st.success());
    let (code, out) = p.cli(&["heap", "m.trace"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("high water: 300 bytes in 2 blocks") && out.contains("still allocated at the end: 150 bytes in 2 blocks"), "{out}");
}

#[test]
fn timing_against_a_saved_run_and_the_hot_functions() {
    let p = Project::new("prof", &[("t", "0.02"), ("run.sh", "sleep $(cat t)\n"), ("h.c", "__attribute__((noinline)) int busy(int n) { volatile int s = 0; while (n--) s += n; return s; }\n__attribute__((noinline)) int idle(void) { return 1; }\nint main(void) { return busy(3) + idle() == 0; }\n")]);
    let args = ["bench", "--runs", "6", "--save", "base.json", "--", "sh", "run.sh"];
    assert_eq!(p.cli(&args).0, 2, "not trusted");
    p.trust();
    if cfg!(windows) {
        println!("skipped: no sh, sleep and false on Windows");
        return;
    }
    assert_eq!(p.cli(&args).0, 0);
    assert_eq!(p.cli(&args).0, 2, "not overwritten");
    assert_eq!(p.cli(&["bench", "--runs", "6", "--baseline", "base.json", "--max-slower", "200%", "--", "sh", "run.sh"]).0, 0);
    p.put("t", "0.3");
    let (code, out) = p.cli(&["bench", "--runs", "6", "--baseline", "base.json", "--max-slower", "50%", "--", "sh", "run.sh"]);
    assert_eq!(code, 3, "{out}");
    assert_eq!(p.cli(&["bench", "--runs", "2", "--", "false"]).0, 3);

    if !host_elf() {
        return;
    }
    run("gcc", &["-O1", "-no-pie", "h.c", "-o", "h"], &p.root);
    let symbols = run("nm", &["h"], &p.root);
    let at = |n: &str| symbols.lines().find(|l| l.ends_with(&format!(" {n}"))).and_then(|l| u64::from_str_radix(l.split(' ').next()?, 16).ok()).unwrap();
    let (busy, idle) = (at("busy"), at("idle"));
    p.put("pc.txt", &format!("{}{}", format!("0x{:x}\n", busy + 1).repeat(8), format!("{idle:x}\n").repeat(2)));
    let (code, out) = p.cli(&["hot", "pc.txt", "--elf", "h"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("80.0 %        8  busy") && out.contains("20.0 %        2  idle"), "{out}");
    p.put("pc.txt", "0x1\n0x2\n");
    assert_eq!(p.cli(&["hot", "pc.txt", "--elf", "h"]).0, 5);
}

#[test]
fn memory_faults_in_plain_words_with_the_line() {
    let p = Project::new("mem", &[("over.c", "#include <stdlib.h>\nint main(void)\n{\n    char *volatile p = malloc(4);\n    p[4] = 1;\n    free(p);\n    return 0;\n}\n"), ("ok.c", "int main(void) { return 0; }\n"), ("bad.c", "int main( {\n")]);
    assert_eq!(p.cli(&["memory-faults", "over.c"]).0, 2, "not trusted");
    p.trust();
    let (code, out) = p.cli(&["memory-faults", "over.c"]);
    // A Windows computer may have no gcc at all: that is said, and it is no pass.
    if cfg!(windows) && Command::new("gcc").arg("--version").output().is_err() {
        assert!(code == 2 && out.contains("the compiler cannot be started"), "{code}: {out}");
        use std::io::Write;
        let _ = writeln!(std::io::stdout().lock(), "\nSKIPPED: no gcc on this computer, so memory faults are NOT proven here");
        return;
    }
    // MinGW brings no memory checks: that is said, and it is no pass.
    if cfg!(windows) && code == 5 && out.contains("Not checked: it does not build") && out.contains("-lasan") {
        println!("skipped: the gcc of this computer has no AddressSanitizer");
        return;
    }
    assert_eq!(code, 3, "{out}");
    assert!(out.contains("FAIL:") && out.contains("over.c:5 in main") && out.contains("over.c:4 in main"), "{out}");
    assert_eq!(p.cli(&["memory-faults", "ok.c"]).0, 0);
    assert_eq!(p.cli(&["memory-faults", "bad.c"]).0, 5);
}

/// A board on a pseudo terminal: prints five readings, then answers what it was sent.
const BOARD: &str = "import os,pty,time,tty\nm,s=pty.openpty()\ntty.setraw(s)\nprint(os.ttyname(s),flush=True)\ntime.sleep(1.0)\nfor i in range(5):\n    os.write(m,b'temp: %d\\n'%(20+i)); time.sleep(0.05)\ngot=os.read(m,100)\nos.write(m,b'got '+got)\ntime.sleep(5)\n";

/// Whether this system has pseudo terminals, on which the boards of these tests stand.
fn terminals() -> bool {
    if cfg!(windows) {
        println!("skipped: no pseudo terminal on Windows, so no board stands here");
    }
    !cfg!(windows)
}

/// The board that prints and answers, and the name of its port.
fn board(code: &str, args: &[&str]) -> (std::process::Child, String) {
    let mut board = Command::new("python3").args(["-c", code]).args(args).stdout(Stdio::piped()).spawn().unwrap();
    let mut port = String::new();
    BufReader::new(board.stdout.take().unwrap()).read_line(&mut port).unwrap();
    (board, port.trim().to_string())
}

#[test]
fn row_29_the_port_and_the_speed_are_picked_and_kept_for_the_project() {
    let p = Project::new("pick", &[("platformio.ini", "[env:uno]\nplatform = atmelavr\nboard = uno\nmonitor_speed = 9600\n")]);
    assert_eq!(p.cli(&["ports", "--pick", "/dev/does-not-exist"]).0, 2);
    if !terminals() {
        return;
    }
    let (mut child, pts) = board(BOARD, &[]);
    // A name of its own, as udev gives it: the number of a pseudo terminal is given again to the next one.
    let port = p.base.join("my-board").to_str().unwrap().to_string();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&pts, &port).unwrap();
    assert_eq!(p.cli(&["ports", "--pick", &port, "--baud", "fast"]).0, 2);
    // The speed that the project says, then one of the person's own.
    let (code, out) = p.cli(&["ports", "--pick", &port]);
    assert!(code == 0 && out.contains(&format!("{port}, 9600 baud (from platformio.ini)")), "{out}");
    let (code, out) = p.cli(&["ports", "--pick", &port, "--baud", "19200"]);
    assert!(code == 0 && out.contains("19200 baud (from your choice)"), "{out}");
    let (code, out) = p.cli(&["ports"]);
    assert!(code == 0 && out.contains(&format!("Chosen for this project: {port} at 19200 baud\n")), "{out}");
    // Another folder has made no choice.
    std::fs::create_dir(p.base.join("other")).unwrap();
    let (_, out) = p.cli(&["ports", "--repo", "../other"]);
    assert!(!out.contains("Chosen for"), "{out}");
    // The port is opened with both, and nobody named them again.
    let (code, out) = p.cli(&["serial", "--seconds", "8", "--send", "hello", "--expect", "got hello"]);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("# {port} at 19200 baud (from your choice)")), "{out}");
    std::fs::remove_file(&port).unwrap();
    // The board is gone: that is said, and no other port is taken for it.
    let (code, out) = p.cli(&["serial", "--seconds", "1"]);
    assert!(code == 2 && out.contains("is not there now"), "{out}");
    assert_eq!(p.cli(&["ports", "--forget"]).0, 0);
    assert!(!p.cli(&["ports"]).1.contains("Chosen for"));
}

/// A board that is silent until it is flashed, and then says what the new program says.
const FLASHED: &str = "import os,pty,sys,time,tty\nm,s=pty.openpty()\ntty.setraw(s)\nprint(os.ttyname(s),flush=True)\nwhile not os.path.exists(sys.argv[1]): time.sleep(0.05)\nnew=open(sys.argv[1],'rb').read()\nfor i in range(200):\n    os.write(m,b'boot '+new); time.sleep(0.1)\n";

#[test]
#[cfg(target_os = "linux")]
fn row_28_one_command_builds_flashes_and_watches_the_port() {
    use std::os::unix::fs::PermissionsExt;
    if common::no_arm_gcc() {
        return;
    }
    let p = Project::new("upload", &[("platformio.ini", "[env:uno]\nplatform = atmelavr\nboard = uno\nmonitor_speed = 9600\n"), ("main.c", "int main(void) { return 0; }\n"), ("version", "v2\n")]);
    let flash = p.root.join("in-the-board");
    let (mut child, port) = board(FLASHED, &[flash.to_str().unwrap()]);
    // It stands for pio: it checks its words, compiles for real, and puts the version into the board.
    let pio = p.base.join("bin/pio");
    std::fs::create_dir_all(pio.parent().unwrap()).unwrap();
    std::fs::write(&pio, format!("#!/bin/sh\ntouch \"$0.ran\"\ntest \"$*\" = \"run --target upload --upload-port {port}\" || exit 9\narm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -c main.c -o main.o || exit 1\ntest -e quiet && exit 0\ncp version part && mv part in-the-board\necho 'avrdude: 924 bytes of flash verified'\n")).unwrap();
    std::fs::set_permissions(&pio, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", p.base.join("bin").display(), std::env::var("PATH").unwrap());
    let go = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("upload").args(args).current_dir(&p.root).env("XDG_CONFIG_HOME", p.base.join("config")).env("PATH", &path).output().unwrap();
        (o.status.code().unwrap(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let all = ["--port", port.as_str(), "--seconds", "8", "--expect", "boot v2", "--yes"];
    // Shown first; and nothing runs before the folder is trusted.
    let (code, out) = go(&all[..6]);
    assert!(code == 5 && out.contains(&format!("PlatformIO: pio run --target upload --upload-port {port}\nThen {port} at 9600 baud (from platformio.ini)")), "{out}");
    assert_eq!(go(&all).0, 2);
    assert!(!p.base.join("bin/pio.ran").exists());
    p.trust();
    // An error in the source: nothing is flashed, and the port is not read.
    p.put("main.c", "int main(void) { return x; }\n");
    let (code, out) = go(&all);
    assert!(code == 3 && out.contains("The build failed") && out.contains("the port was not read") && !flash.exists(), "{out}");
    // The tool ends well and says nothing of the board: what comes from the port proves nothing.
    p.put("main.c", "int main(void) { return 0; }\n");
    p.put("quiet", "");
    let (code, out) = go(&["--port", &port, "--seconds", "1", "--yes"]);
    assert!(code == 5 && out.contains("Upload not checked"), "{out}");
    std::fs::remove_file(p.root.join("quiet")).unwrap();
    // One command from the source to the first words of the new program.
    let (code, out) = go(&all);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(code, 0, "{out}");
    let at = |t: &str| out.find(t).unwrap_or_else(|| panic!("{t}: {out}"));
    assert!(at("Uploaded. The tool said: avrdude: 924 bytes of flash verified") < at("  boot v2"), "{out}");
}

#[test]
fn the_plot_is_drawn_while_the_board_still_talks() {
    if !terminals() {
        return;
    }
    let p = Project::new("live", &[]);
    let mut board = Command::new("python3").args(["-c", BOARD]).stdout(Stdio::piped()).spawn().unwrap();
    let mut port = String::new();
    BufReader::new(board.stdout.take().unwrap()).read_line(&mut port).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["serial", "--port", port.trim(), "--baud", "9600", "--seconds", "12", "--plot", "live.svg"]).current_dir(&p.root).stdout(Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(5));
    let during = std::fs::read_to_string(p.root.join("live.svg")).unwrap_or_default();
    let still_running = cli.try_wait().unwrap().is_none();
    let _ = cli.kill();
    let _ = cli.wait();
    let _ = board.kill();
    let _ = board.wait();
    assert!(still_running && during.contains("<polyline") && during.contains("temp: 4 points"), "{during}");
}

#[test]
fn the_serial_port_is_read_saved_answered_and_drawn() {
    let p = Project::new("serial", &[("platformio.ini", "[env:uno]\nplatform = atmelavr\nboard = uno\nmonitor_speed = 9600\n")]);
    let (_, out) = p.cli(&["ports"]);
    assert!(out.contains("Speed of this project: 9600 (from platformio.ini)"), "{out}");
    p.put("raw.log", "temp: 1\ntemp: 2\ntemp: 6\n");
    let (code, out) = p.cli(&["plot", "raw.log", "--svg", "r.svg"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("temp: 3 points, min 1, max 6, mean 3.0000") && p.read("r.svg").contains("<polyline"), "{out}");
    assert_eq!(p.cli(&["plot", "raw.log", "--svg", "r.svg"]).0, 2, "not overwritten");
    assert_eq!(p.cli(&["plot", "raw.log", "--svg", "s.svg", "--channel", "none"]).0, 2);
    assert_eq!(p.cli(&["serial", "--port", "/dev/does-not-exist", "--baud", "9600"]).0, 2);
    if !terminals() {
        return;
    }
    let mut board = Command::new("python3").args(["-c", BOARD]).stdout(Stdio::piped()).spawn().unwrap();
    let mut port = String::new();
    BufReader::new(board.stdout.take().unwrap()).read_line(&mut port).unwrap();
    let (code, out) = p.cli(&["serial", "--port", port.trim(), "--seconds", "8", "--send", "hello", "--expect", "got hello", "--out", "b.log", "--plot", "live.svg"]);
    let _ = board.kill();
    let _ = board.wait();
    assert_eq!(code, 0, "{out}");
    let log = p.read("b.log");
    assert!(log.contains("9600 baud (from platformio.ini)") && log.contains("  > hello") && log.contains("  temp: 24") && log.contains("  got hello"), "{log}");
    assert!(p.read("live.svg").contains("<polyline"));
    // The first line may have begun before we listened, so it gives no point: 21, 22, 23, 24 have the mean 22.5.
    let (_, out) = p.cli(&["plot", "b.log", "--svg", "p.svg", "--channel", "temp"]);
    assert!(out.contains("temp: ") && out.contains("max 24"), "{out}");
}

//! Firmware in an emulator (row 92): `kernel-cli emulate IMAGE --on native|QEMU-MACHINE --expect TEXT [--expect ...]
//! [--reject TEXT ...] [--seconds 30] [--out LOG] [--repo PROJECT]`.
//!
//! `native` runs an image that was built for this computer, as Zephyr's native_sim makes one (build/zephyr/zephyr.exe). Any
//! other word is a machine of QEMU, such as mps2-an386 or virt: the program is chosen by the processor in the ELF, the
//! first serial port and semihosting go to the log. Renode is not started from here.
//!
//! Firmware does not end by itself, so the run is over when every `--expect` text was printed in its order, when the program
//! ends, or when the time is over. PASS needs an `--expect`: a program that only started shows nothing. A `--reject` text
//! fails the run, also when it stands before the last text that is expected. What the emulator does not model (your sensors,
//! the timing) is not shown by a PASS.
//!
//! This runs the project's own program, so the folder must be trusted.
//!
//! The window runs it too ([`Live`]): on Mac and Linux QEMU gives the serial port of the firmware as a port of this
//! computer, so the serial monitor shows it like the line of a board. On Windows the window shows what it writes into a
//! file. Either way a debugger can be attached.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use quarter_cdev::proc::Group;

use crate::field::{self, Line, Out, answer, verdict};
use crate::unit_tests::{Room, own, watch};

pub const USAGE: &str = "kernel-cli emulate IMAGE --on native|MACHINE --expect TEXT [--expect TEXT ...] [--reject TEXT ...] [--seconds 30] [--out LOG] [--repo PROJECT] [--json]\n\n  IMAGE     the ELF, from the project's top folder\n  --on      native (Zephyr native_sim, built for this computer), or a machine of QEMU (qemu-system-arm -M help)\n  --expect  a text that has to be printed; several have to come in this order\n  --reject  a text that must not be printed, such as ASSERT\n\nExit 0 every text came, 3 one did not or a rejected one did, 5 nothing was asked, 2 bad input.";

/// QEMU's program for the processor that the ELF is for.
fn emulator(e: &quarter_elf_size::Elf) -> Result<&'static str, String> {
    match (e.machine, e.bits) {
        (40, _) => Ok("qemu-system-arm"),
        (183, _) => Ok("qemu-system-aarch64"),
        (243, 32) => Ok("qemu-system-riscv32"),
        (243, _) => Ok("qemu-system-riscv64"),
        (94, _) => Ok("qemu-system-xtensa"),
        _ => Err(format!("no program of QEMU is known here for {}", e.processor())),
    }
}

/// The program of QEMU that runs this ELF, and the machines of QEMU that the window offers for it: name, and what chip it
/// stands for. The first is the one tried most.
pub fn choices(image: &Path) -> Result<(&'static str, &'static [(&'static str, &'static str)]), String> {
    let elf = quarter_elf_size::Elf::open(image)?;
    let program = emulator(&elf)?;
    let machines: &'static [(&'static str, &'static str)] = match program {
        "qemu-system-arm" => &[("mps2-an386", "Cortex-M4"), ("mps2-an385", "Cortex-M3"), ("mps2-an500", "Cortex-M7"), ("netduinoplus2", "STM32F405"), ("stm32vldiscovery", "STM32F100"), ("lm3s6965evb", "TI LM3S6965"), ("microbit", "micro:bit, nRF51")],
        "qemu-system-aarch64" => &[("virt", "Arm 64-bit, general")],
        "qemu-system-riscv32" => &[("virt", "RISC-V 32-bit, general"), ("sifive_e", "SiFive E")],
        "qemu-system-riscv64" => &[("virt", "RISC-V 64-bit, general")],
        _ => return Err(format!("QEMU as it is usually installed has no chip for {}", elf.processor())),
    };
    Ok((program, machines))
}

/// The newest `.elf` at the top of the project or in its build folder, for a project whose tool Kernel does not know.
pub fn newest_elf(root: &Path) -> Option<PathBuf> {
    [root.to_path_buf(), root.join("build")]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("elf")) && p.is_file())
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// The serial port that QEMU said it made, from a whole line of what it printed.
fn pty_of(said: &str) -> Option<String> {
    said.split_inclusive('\n').filter(|l| l.ends_with('\n')).find_map(|l| {
        let after = ["filename=pty:", "redirected to "].iter().find_map(|k| l.split_once(k).map(|x| x.1))?;
        after.split_whitespace().next().filter(|p| p.starts_with("/dev/")).map(str::to_string)
    })
}

/// The example that needs no board: firmware for QEMU that prints, faults on purpose, and has an SVD file and an RTT
/// block. Puts it into `parent/no-board`; a file that somebody has changed stays as it is. Gives the folder, and whether it
/// was made now.
pub fn sample(parent: &Path) -> Result<(PathBuf, bool), String> {
    let root = parent.join("no-board");
    let made = !root.exists();
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    for (name, text) in [
        ("main.c", include_str!("../sample-noboard/main.c")),
        ("link.ld", include_str!("../sample-noboard/link.ld")),
        ("Makefile", include_str!("../sample-noboard/Makefile.txt")),
        ("mps2.svd", include_str!("../sample-noboard/mps2.svd")),
        ("README.md", include_str!("../sample-noboard/README.md")),
    ] {
        let file = root.join(name);
        if !file.exists() {
            std::fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))?;
        }
    }
    Ok((root, made))
}

/// The most that a run may print before it is ended: a program that prints in a loop would fill the disk.
const MOST_PRINTED: u64 = 32 * 1024 * 1024;
/// How much of the end of the output [`Live::lines`] reads.
const TAIL: u64 = 16 * 1024;

/// Firmware that runs in QEMU now. Dropping it ends QEMU. With a serial port of its own (Mac and Linux) the processor
/// stands until [`Live::go`], so the serial monitor can open the port before the first line is printed. On Windows QEMU
/// writes the serial line into a file, which [`Live::lines`] reads.
pub struct Live {
    // Dropped in this order: QEMU ends, then its folder goes.
    qemu: Group,
    log: PathBuf,
    /// The serial port of the firmware, such as /dev/ttys004. Empty when it writes into a file.
    pub port: String,
    uart: PathBuf,
    /// Where QEMU listens for a debugger, as HOST:PORT.
    pub gdb: String,
    _room: Room,
}

impl Live {
    /// Starts `program` (a path to QEMU) with the image of the project at `root`, which the person has to trust.
    pub fn start(program: &Path, root: &Path, image: &Path, machine: &str) -> Result<Live, String> {
        let root = crate::place::real(root).map_err(|e| format!("{}: {e}", root.display()))?;
        crate::trust::check(&root)?;
        let image = own(&root, image)?;
        Live::spawn(program, &root, &image, machine, !cfg!(windows))
    }

    fn spawn(program: &Path, root: &Path, image: &Path, machine: &str, pty: bool) -> Result<Live, String> {
        static TURN: AtomicU64 = AtomicU64::new(0);
        let room = Room::new(&format!("live-{}", TURN.fetch_add(1, Ordering::Relaxed)))?;
        let (log, uart) = (room.0.join("qemu"), room.0.join("uart"));
        let file = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        let second = file.try_clone().map_err(|e| e.to_string())?;
        // A port that is free now, for the debugger. Only this computer reaches it.
        let free = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| format!("no free port for the debugger: {e}"))?.port();
        let gdb = format!("127.0.0.1:{free}");
        let mut c = Command::new(program);
        c.args(["-M", machine, "-display", "none", "-gdb"]).arg(format!("tcp:{gdb}"));
        // One port for the first serial line and for semihosting, so both are seen in one place.
        if pty {
            c.args(["-monitor", "stdio", "-S", "-chardev", "pty,id=uart,mux=on"]);
        } else {
            // A comma in a path is written twice for QEMU.
            c.args(["-monitor", "none", "-chardev"]).arg(format!("file,id=uart,mux=on,path={}", uart.display().to_string().replace(',', ",,")));
        }
        c.args(["-serial", "chardev:uart", "-semihosting-config", "enable=on,target=native,chardev=uart"]);
        // Without this the RISC-V board starts its own firmware where the program lies, and Arm 64 takes a 32-bit core.
        if machine == "virt" {
            let name = program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if name.contains("riscv") {
                c.args(["-bios", "none"]);
            } else if name.contains("aarch64") {
                c.args(["-cpu", "cortex-a53"]);
            }
        }
        c.arg("-kernel").arg(image).current_dir(root).stdin(Stdio::piped()).stdout(file).stderr(second);
        let mut qemu = Group::spawn(c, None).map_err(|e| format!("QEMU could not start: {e}"))?;
        if let Some(monitor) = qemu.child.stdin.as_mut().filter(|_| pty) {
            let _ = monitor.write_all(b"info chardev\n");
        }
        let began = Instant::now();
        loop {
            let said = std::fs::read(&log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let port = pty.then(|| pty_of(&said)).flatten();
            if let Some(port) = port {
                return Ok(Live { qemu, log, port, uart, gdb, _room: room });
            }
            if qemu.ended().is_some() {
                // A short program can be over before the first look: what it printed is still shown.
                if !pty && std::fs::metadata(&uart).is_ok_and(|m| m.len() > 0) {
                    return Ok(Live { qemu, log, port: String::new(), uart, gdb, _room: room });
                }
                return Err(format!("QEMU ended at once. It said: {}", last_words(&said)));
            }
            // Without a port to wait for, a QEMU that still runs after a moment has taken its words.
            if !pty && began.elapsed() > Duration::from_millis(700) {
                return Ok(Live { qemu, log, port: String::new(), uart, gdb, _room: room });
            }
            if began.elapsed() > Duration::from_secs(10) {
                return Err(format!("QEMU gave no serial port in 10 s. It said: {}", last_words(&said)));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Lets the processor run, when it was started standing.
    pub fn go(&mut self) {
        if let Some(monitor) = self.qemu.child.stdin.as_mut() {
            let _ = monitor.write_all(b"c\n").and_then(|()| monitor.flush());
        }
    }

    /// The last lines that the firmware printed into the file.
    pub fn lines(&self) -> Vec<String> {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut f) = std::fs::File::open(&self.uart) else { return vec![] };
        let len = f.metadata().map_or(0, |m| m.len());
        let from = len.saturating_sub(TAIL);
        let mut b = vec![];
        if f.seek(SeekFrom::Start(from)).is_err() || f.take(TAIL).read_to_end(&mut b).is_err() {
            return vec![];
        }
        // The first line of a tail is a part of one.
        String::from_utf8_lossy(&b).lines().skip(usize::from(from > 0)).map(|l| l.trim_end().to_string()).collect()
    }

    /// Once QEMU has ended: how, with its last words. A run that printed too much is ended here.
    pub fn ended(&mut self) -> Option<String> {
        if std::fs::metadata(&self.uart).is_ok_and(|m| m.len() > MOST_PRINTED) {
            self.qemu.kill();
            return Some("Stopped: the program printed more than 32 MB.".into());
        }
        let (code, _) = self.qemu.ended()?;
        let said = std::fs::read(&self.log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        Some(if code == 0 { "The program ended by itself.".to_string() } else { format!("QEMU ended with {code}: {}", last_words(&said)) })
    }
}

/// The last lines of QEMU itself, without the echo of what was typed into its monitor.
fn last_words(said: &str) -> String {
    let lines: Vec<&str> = said.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("(qemu)") && !l.starts_with("QEMU ") && !l.contains("redirected to") && !l.contains("filename=")).collect();
    match lines.len() {
        0 => "nothing".to_string(),
        n => lines[n.saturating_sub(3)..].join(" / "),
    }
}

/// How many of the texts were printed, each after the one before it.
fn reached(said: &str, expect: &[&str]) -> usize {
    let mut at = 0;
    for (i, x) in expect.iter().enumerate() {
        match said[at..].find(x) {
            Some(p) => at += p + x.len(),
            None => return i,
        }
    }
    expect.len()
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["on", "expect", "reject", "seconds", "out", "repo"], &["json"], USAGE)?;
    let root = crate::place::real(o.one("repo")?.unwrap_or(".")).map_err(|e| format!("--repo: {e}"))?;
    let image = own(&root, Path::new(&o.files(1, USAGE)?[0]))?;
    let on = o.need("on", USAGE)?;
    let limit = o.one("seconds")?.map_or(Ok(30), |s| s.parse::<u64>().ok().filter(|s| (1..=3600).contains(s)).ok_or("--seconds is 1 to 3600"))?;
    let (expect, reject) = (o.many("expect"), o.many("reject"));
    if expect.iter().chain(&reject).any(|x| x.is_empty()) {
        return Err("an --expect or --reject text is empty".into());
    }
    let elf = quarter_elf_size::Elf::open(&image)?;
    if let Some(out) = o.one("out")?.filter(|p| Path::new(p).symlink_metadata().is_ok()) {
        return Err(format!("{out} is there already: it is not overwritten"));
    }
    let mut c = if on == "native" {
        Command::new(&image)
    } else {
        if !on.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) || on.starts_with('-') {
            return Err(format!("\"{on}\" is not the name of a machine"));
        }
        let mut q = Command::new(emulator(&elf)?);
        q.args(["-M", on, "-display", "none", "-monitor", "none", "-serial", "stdio", "-semihosting-config", "enable=on,target=native", "-kernel"]).arg(&image);
        q
    };
    crate::run_task::trusted(&root)?;
    let room = Room::new("emulate")?;
    let done = |said: &str| (!expect.is_empty() && reached(said, &expect) == expect.len()) || reject.iter().any(|x| said.contains(x));
    let r = watch(c.current_dir(&root), &room.0.join("said"), Duration::from_secs(limit), &done)?;
    let mut lines = vec![];
    let held = |what: &str, ok: bool, found: String| Line::new(verdict(what, None, found, None, None, "", answer(ok)), "");
    let came = reached(&r.said, &expect);
    for (i, x) in expect.iter().enumerate() {
        lines.push(held(&format!("Printed \"{x}\""), i < came, if i < came { "yes, in its order".into() } else if i == came { format!("not in {limit} s, or not after the text before it") } else { "not reached".into() }));
    }
    for x in &reject {
        let found = r.said.lines().find(|l| l.contains(x));
        lines.push(held(&format!("Never printed \"{x}\""), found.is_none(), found.map_or_else(|| "not up to where the run was stopped".into(), |l| l.trim().to_string())));
    }
    match r.code {
        Some(0) => {}
        Some(n) => lines.push(held("End of the program", false, format!("it ended with {n}"))),
        None if !r.stopped => lines.push(held("End of the program", false, "it was ended by a signal".into())),
        None => {}
    }
    if expect.is_empty() {
        lines.push(Line::open("What it does", "no --expect: that the program started shows nothing"));
    }
    let mut head: Vec<String> = r.said.lines().take(200).map(|l| format!("  | {l}")).collect();
    if let Some(out) = o.one("out")? {
        crate::sheet::write_new(Path::new(out), r.said.as_bytes())?;
        head.push(format!("The log is in {out}."));
    }
    let bytes = std::fs::read(&image).map_err(|e| e.to_string())?;
    let facts = vec![("image".into(), format!("{}, SHA-256 {}", elf.processor(), quarter_report::sha256(&bytes))), ("runs on".into(), if on == "native" { "this computer".into() } else { format!("QEMU, machine {on}") })];
    let out = Out { title: "Firmware in an emulator".into(), head, facts, lines, notes: vec!["an emulator has no sensors of yours and not the chip's timing: a PASS is about what the program printed".into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_written_once_and_its_svd_is_read() {
        let d = std::env::temp_dir().join(format!("kernel-noboard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let (root, made) = sample(&d).unwrap();
        assert!(made && root.join("Makefile").is_file());
        assert_eq!(crate::svd::names(&root.join("mps2.svd")), Ok(vec!["UART0".to_string()]));
        std::fs::write(root.join("main.c"), "mine").unwrap();
        assert!(!sample(&d).unwrap().1);
        assert_eq!(std::fs::read_to_string(root.join("main.c")).unwrap(), "mine");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_port_is_read_from_both_ways_qemu_says_it() {
        assert_eq!(pty_of("char device redirected to /dev/pts/3 (label uart-base)\n").as_deref(), Some("/dev/pts/3"));
        assert_eq!(pty_of("QEMU 9.2 monitor\n(qemu) info chardev\nuart-base: filename=pty:/dev/ttys004\n").as_deref(), Some("/dev/ttys004"));
        assert_eq!(pty_of("char device redirected to /dev/pts/1"), None, "the line is not whole yet");
        assert_eq!(pty_of("qemu-system-arm: unsupported machine type\n"), None);
    }

    /// A stand-in for QEMU: says a port, waits for the word to go on, and ends.
    #[cfg(unix)]
    #[test]
    fn a_run_waits_for_go_and_tells_how_it_ended() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("kernel-live-{}-stand-in", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let put = |name: &str, text: &str| {
            let p = d.join(name);
            std::fs::write(&p, text).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let qemu = put("qemu", "#!/bin/sh\necho 'char device redirected to /dev/pts/99 (label uart-base)'\nwhile read word; do [ \"$word\" = c ] && break; done\necho 'no such thing' >&2\nexit 7\n");
        let mut live = Live::spawn(&qemu, &d, &d.join("fw.elf"), "mps2-an386", true).unwrap();
        assert_eq!(live.port, "/dev/pts/99");
        assert_eq!(live.ended(), None, "it stands until it is let go on");
        live.go();
        let until = Instant::now() + Duration::from_secs(10);
        let how = loop {
            if let Some(how) = live.ended() {
                break how;
            }
            assert!(Instant::now() < until, "the stand-in did not end");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(how, "QEMU ended with 7: no such thing");
        let broken = put("broken", "#!/bin/sh\necho 'unsupported machine type' >&2\nexit 1\n");
        let why = Live::spawn(&broken, &d, &d.join("fw.elf"), "x", true).map(|_| ()).unwrap_err();
        assert!(why.contains("ended at once") && why.contains("unsupported machine type"), "{why}");
        // Without a port the serial line goes into a file, which is read.
        let writes = put("writes", "#!/bin/sh\nfor a; do case $a in file,id=uart*) f=${a#*path=};; esac; done\nprintf 'boot\\nready\\n' > \"$f\"\nsleep 5\n");
        let live = Live::spawn(&writes, &d, &d.join("fw.elf"), "mps2-an386", false).unwrap();
        assert_eq!((live.port.as_str(), live.lines()), ("", vec!["boot".to_string(), "ready".to_string()]));
        assert!(live.gdb.starts_with("127.0.0.1:"), "{}", live.gdb);
        std::fs::remove_dir_all(d).unwrap();
    }
}

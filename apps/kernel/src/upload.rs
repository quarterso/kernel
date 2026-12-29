//! Upload and watch, in one press (next version, feature 1, engine side). The project's own flash task runs, as Kernel
//! already finds it (PlatformIO, ESP-IDF, Zephyr west, Arduino, embedded Rust, Pico SDK), and what it printed is read
//! for one of a few plain answers: the board took it, no board, the port is held, the build failed, the program is not
//! here, or another failure in the tool's own words.
//!
//! A tool that ends well but says nothing that shows the board took the firmware is "not checked". That is never told
//! as success: only a tool's own sign (esptool's "Hash of data verified", avrdude's "bytes of flash verified" and the
//! others below) is.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use quarter_compat::{Task, TaskSource};

/// The tools Kernel knows how to upload with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    PlatformIo,
    EspIdf,
    West,
    Arduino,
    CargoEmbed,
    Pico,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::PlatformIo => "PlatformIO",
            Tool::EspIdf => "ESP-IDF",
            Tool::West => "Zephyr west",
            Tool::Arduino => "Arduino CLI",
            Tool::CargoEmbed => "cargo embed",
            Tool::Pico => "Pico SDK",
        }
    }

    /// Whether the tool is told the serial port. The others load through a debug probe or USB of their own, and only
    /// the monitor needs the port.
    pub fn takes_port(self) -> bool {
        matches!(self, Tool::PlatformIo | Tool::EspIdf | Tool::Arduino)
    }
}

/// What one press runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub tool: Tool,
    /// The task it comes from, as the Run list names it.
    pub task: String,
    /// The line without a port in it.
    pub command: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// The speed the firmware talks at, and where that was read. None: nothing said it, 115200 is a guess.
    pub speed: u32,
    pub speed_from: Option<String>,
    pub warning: Option<String>,
}

/// The upload of a project, from the tasks Kernel found in it. None when it has no flash task of a known tool.
pub fn plan(tasks: &[Task], root: &Path) -> Option<Plan> {
    let (tool, task, command) = flash_task(tasks)?;
    let (speed, speed_from) = speed(tool, root);
    Some(Plan { tool, task: task.name.clone(), command, cwd: task.cwd.clone(), env: task.env.clone(), speed, speed_from, warning: task.warning.clone() })
}

/// Which tool would upload, without reading any file: cheap enough for every picture of the window.
pub fn tool(tasks: &[Task]) -> Option<Tool> {
    flash_task(tasks).map(|f| f.0)
}

fn flash_task(tasks: &[Task]) -> Option<(Tool, &Task, String)> {
    let find = |tool: &str, name: &str| tasks.iter().find(|t| matches!(t.source, TaskSource::Framework(s) if s == tool) && t.name == format!("{tool}: {name}"));
    // The flash task without the monitor of the tool: Kernel's monitor watches, and a monitor in a task never ends.
    if let Some(t) = find("pio", "upload") {
        Some((Tool::PlatformIo, t, t.command.clone()))
    } else if let Some(t) = find("idf", "flash and monitor") {
        Some((Tool::EspIdf, t, "idf.py flash".to_string()))
    } else if let Some(t) = find("west", "flash") {
        Some((Tool::West, t, t.command.clone()))
    } else if let Some(t) = find("arduino", "upload") {
        // `arduino-cli upload` sends what was built last; one press builds first, as the Arduino IDE does.
        Some((Tool::Arduino, t, "arduino-cli compile --upload".to_string()))
    } else if let Some(t) = find("embedded rust", "flash and run") {
        Some((Tool::CargoEmbed, t, t.command.clone()))
    } else {
        find("pico", "load onto the board").map(|t| (Tool::Pico, t, t.command.clone()))
    }
}

/// The speed of the serial line, from the project's own files.
pub fn speed(tool: Tool, root: &Path) -> (u32, Option<String>) {
    let read = |f: &str| std::fs::read_to_string(root.join(f)).unwrap_or_default();
    let number = |s: &str| s.trim().trim_matches('"').parse::<u32>().ok().filter(|n| (300..=12_000_000).contains(n));
    let found = match tool {
        Tool::PlatformIo => read("platformio.ini").lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "monitor_speed").then(|| number(v.split(';').next().unwrap_or_default()))?
        }).map(|n| (n, "platformio.ini")),
        Tool::EspIdf => {
            let s = read("sdkconfig");
            ["CONFIG_ESPTOOLPY_MONITOR_BAUD=", "CONFIG_ESP_CONSOLE_UART_BAUDRATE=", "CONFIG_CONSOLE_UART_BAUDRATE="].iter().find_map(|k| s.lines().find_map(|l| number(l.strip_prefix(k)?))).map(|n| (n, "sdkconfig"))
        }
        Tool::Arduino => std::fs::read_dir(root).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "ino")).find_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            let at = text.find("Serial.begin(")? + "Serial.begin(".len();
            number(text[at..].split([')', ',']).next()?).map(|n| (n, "the sketch's Serial.begin"))
        }),
        Tool::West | Tool::CargoEmbed | Tool::Pico => None,
    };
    found.map_or((115_200, None), |(n, f)| (n, Some(f.to_string())))
}

/// The line that runs, with the port in it where the tool takes one.
pub fn command(plan: &Plan, port: Option<&str>) -> Result<String, String> {
    let Some(port) = port.filter(|_| plan.tool.takes_port()) else { return Ok(plan.command.clone()) };
    // A port name is a path or COM3. Anything else would be read by the shell.
    if port.is_empty() || !port.chars().all(|c| c.is_ascii_alphanumeric() || "/._:-".contains(c)) {
        return Err(format!("the port name {port:?} has signs the shell would read"));
    }
    Ok(match plan.tool {
        Tool::PlatformIo => format!("{} --upload-port {port}", plan.command),
        Tool::EspIdf => plan.command.replacen("idf.py ", &format!("idf.py -p {port} "), 1),
        Tool::Arduino => format!("{} -p {port}", plan.command),
        _ => plan.command.clone(),
    })
}

/// How it ended, in a few plain answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The tool said in its own words that the board has the firmware. `sign` is that line.
    Uploaded { sign: String },
    /// It ended without an error, but nothing it printed shows that the board took the firmware.
    NotChecked,
    NoBoard(String),
    PortBusy(String),
    /// The port is there, but this user may not open it.
    NotAllowed(String),
    BuildFailed(String),
    /// The program is not on this computer.
    Missing(String),
    Failed(String),
    Stopped,
    TooLong(Duration),
}

impl Outcome {
    /// Only an upload that the tool confirmed is good. Not checked is not.
    pub fn good(&self) -> bool {
        matches!(self, Outcome::Uploaded { .. })
    }

    /// The board was reached and may run something new: the monitor opens with a marker line.
    pub fn watch(&self) -> bool {
        matches!(self, Outcome::Uploaded { .. } | Outcome::NotChecked)
    }

    pub fn title(&self) -> &'static str {
        match self {
            Outcome::Uploaded { .. } => "Uploaded",
            Outcome::NotChecked => "Upload not checked",
            Outcome::NoBoard(_) => "No board found",
            Outcome::PortBusy(_) => "The port is busy",
            Outcome::NotAllowed(_) => "The port may not be opened",
            Outcome::BuildFailed(_) => "The build failed",
            Outcome::Missing(_) => "The upload tool is not on this computer",
            Outcome::Failed(_) => "The upload failed",
            Outcome::Stopped => "Stopped",
            Outcome::TooLong(_) => "The upload took too long",
        }
    }

    /// What to do, and the tool's own line where there is one.
    pub fn detail(&self) -> String {
        match self {
            Outcome::Uploaded { sign } => format!("The tool said: {sign}"),
            Outcome::NotChecked => "The tool ended without an error, but said nothing that shows the board took the firmware. Look at what it printed before you trust it.".into(),
            Outcome::NoBoard(l) => format!("Plug the board in with a cable that carries data, or put it in its download mode, and try again. The tool said: {l}"),
            Outcome::PortBusy(l) => format!("Another program holds the port: close its serial monitor, then try again. The tool said: {l}"),
            Outcome::NotAllowed(l) => format!("On Linux, your user has to be in the group dialout, then log in again. The tool said: {l}"),
            Outcome::BuildFailed(l) => format!("Nothing was sent to the board. The first error: {l}"),
            Outcome::Missing(p) => format!("{p} is needed for this upload."),
            Outcome::Failed(l) => format!("The tool said: {l}"),
            Outcome::Stopped => "The upload was stopped before it ended. The board may hold the old firmware, or none.".into(),
            Outcome::TooLong(d) => format!("It was stopped after {} minutes. The board may hold the old firmware, or none.", d.as_secs() / 60),
        }
    }
}

/// Lines that show a board took the firmware, in the words of the tools that print them.
const SIGNS: &[&str] = &[
    "hash of data verified",        // esptool (ESP-IDF, PlatformIO and Arduino on ESP32)
    "bytes of flash verified",      // avrdude
    "verify successful",            // bossac
    "verified ok",                  // OpenOCD, nrfjprog
    "download verified successfully", // STM32CubeProgrammer
    "flashed successfully",         // west with nrfjprog
    "file downloaded successfully", // dfu-util
    "finished flashing",            // probe-rs
];

/// Said when the port is not there, or the board does not answer.
const NO_BOARD: &[&str] = &[
    "failed to connect to esp",
    "no serial data received",
    "please specify `upload_port`",
    "please specify upload_port",
    "no upload port",
    "port not found",
    "couldn't find a board",
    "could not find a board",
    "no device found",
    "device not found",
    "no probes were found",
    "no probe was found",
    "no connected probes",
    "probe could not be found",
    "no accessible rp",
    "no dfu capable usb device",
    "programmer is not responding",
    "not in sync",
    "unable to find a matching device",
    "libusb_error_not_found",
    "could not open port",
    "can't open device",
    "no such file or directory: '/dev/",
    "error: open failed",
];

const BUSY: &[&str] = &["device or resource busy", "resource busy", "errno 16", "access is denied", "could not exclusively lock", "already in use", "port is in use", "port is already open"];

const BUILD: &[&str] = &[": error:", "error[e", "error: could not compile", "fatal error:", "compilation error", "error compiling", "compilation terminated", "undefined reference to", "collect2: error", "overflowed by", "cmake error", "ninja: build stopped", "make: ***", "*** [.pio/build"];

/// The answer from the exit code and what the tool printed. `port_there` says whether the port that was named is on
/// this computer now: esptool says "busy or doesn't exist" for both.
pub fn judge(exit: Option<i32>, out: &str, port_there: bool) -> Outcome {
    let lines: Vec<&str> = out.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let first = |words: &[&str]| lines.iter().find(|l| { let low = l.to_lowercase(); words.iter().any(|w| low.contains(w)) }).map(|l| short(l));
    if exit == Some(0) {
        if let Some(sign) = first(SIGNS).or_else(|| pio_success(&lines)).or_else(|| picotool_ok(&lines)) {
            return Outcome::Uploaded { sign };
        }
        return Outcome::NotChecked;
    }
    if exit == Some(127) || exit == Some(9009) {
        let missing = first(&["command not found", "not found", "is not recognized"]).unwrap_or_else(|| "a program".into());
        return Outcome::Missing(missing);
    }
    if let Some(l) = first(&["busy or doesn't exist", "busy or does not exist"]) {
        return if port_there { Outcome::PortBusy(l) } else { Outcome::NoBoard(l) };
    }
    if let Some(l) = first(BUSY) {
        return Outcome::PortBusy(l);
    }
    if let Some(l) = lines.iter().find(|l| { let low = l.to_lowercase(); low.contains("permission denied") && (low.contains("/dev/") || low.contains("tty")) }) {
        return Outcome::NotAllowed(short(l));
    }
    if let Some(l) = first(NO_BOARD) {
        return Outcome::NoBoard(l);
    }
    if let Some(l) = first(BUILD) {
        return Outcome::BuildFailed(l);
    }
    if let Some(l) = first(&["command not found", "is not recognized as an internal or external command"]) {
        return Outcome::Missing(l);
    }
    Outcome::Failed(lines.iter().rev().find(|l| !l.starts_with('=') && !l.starts_with('*')).or(lines.last()).map_or_else(|| format!("it ended with code {}", exit.map_or("none".into(), |c| c.to_string())), |l| short(l)))
}

/// PlatformIO's "[SUCCESS]" counts only after it said it uploaded: a build alone says it too.
fn pio_success(lines: &[&str]) -> Option<String> {
    let up = lines.iter().position(|l| l.starts_with("Uploading ") || l.contains("Configuring upload protocol"))?;
    lines[up..].iter().find(|l| l.contains("[SUCCESS]")).map(|l| short(l))
}

/// picotool prints "OK" on a line of its own after "Verifying Flash".
fn picotool_ok(lines: &[&str]) -> Option<String> {
    let v = lines.iter().position(|l| l.starts_with("Verifying Flash"))?;
    lines[v..].iter().any(|l| *l == "OK").then(|| short(lines[v]))
}

fn short(l: &str) -> String {
    let l = l.trim();
    if l.chars().count() > 220 { format!("{}…", l.chars().take(220).collect::<String>()) } else { l.to_string() }
}

/// The serial port the tool used, where it printed it.
pub fn port_in(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix("Serial port ").or_else(|| l.strip_prefix("Auto-detected: ")).or_else(|| l.split_once("Using Port").map(|(_, r)| r.trim_start_matches([' ', ':'])))?;
        let p = rest.split_whitespace().next()?.trim_end_matches([',', '.']);
        (p.starts_with("/dev/") || p.to_uppercase().starts_with("COM")).then(|| p.to_string())
    })
}

/// Which port to upload to and watch: the one the monitor had open, else the only board there is. With several and none
/// open, the tool picks and the monitor follows what it printed.
pub fn pick(held: Option<&str>, boards: &[String]) -> Option<String> {
    held.map(String::from).or_else(|| (boards.len() == 1).then(|| boards[0].clone()))
}

/// How the line is started: a login shell finds tools that a profile puts on the path, as PlatformIO's does.
#[derive(Debug, Clone)]
pub struct Shell {
    pub program: String,
    pub args: Vec<String>,
}

impl Shell {
    pub fn login() -> Shell {
        if cfg!(windows) {
            Shell { program: "cmd.exe".into(), args: vec!["/d".into(), "/s".into(), "/c".into()] }
        } else {
            Shell { program: std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()), args: vec!["-l".into(), "-c".into()] }
        }
    }

    pub fn plain() -> Shell {
        if cfg!(windows) { Shell::login() } else { Shell { program: "/bin/sh".into(), args: vec!["-c".into()] } }
    }
}

/// The shell with one line to run.
fn start(shell: &Shell, line: &str) -> Command {
    let mut c = Command::new(&shell.program);
    c.args(&shell.args);
    // cmd does not know the \" that is written for a quote in an argument. So the line goes to it as it stands, in the two
    // quotes that /s takes off.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::raw_arg(&mut c, format!("\"{line}\""));
    #[cfg(not(windows))]
    c.arg(line);
    c
}

/// What a run gave.
#[derive(Debug, Clone)]
pub struct Done {
    pub outcome: Outcome,
    pub output: String,
    /// The port to watch afterwards: the one given, else the one the tool printed.
    pub port: Option<String>,
    pub took: Duration,
}

/// Runs the upload and waits for it. Each line it prints goes to `line` as it comes. `stop` ends it early; so does
/// `limit`. `extra` is added to the environment (the tests put their stand-in tools first on the path with it).
pub fn run(plan: &Plan, port: Option<&str>, boards: &[String], shell: &Shell, extra: &[(String, String)], limit: Duration, stop: &AtomicBool, mut line: impl FnMut(&str)) -> Done {
    let began = Instant::now();
    let done = |outcome, output: String, port: Option<String>| Done { outcome, output, port, took: began.elapsed() };
    // The project's own build and upload line (A37): it waits for the folder to be trusted.
    if let Err(e) = crate::trust::check(&plan.cwd) {
        return done(Outcome::Failed(e), String::new(), None);
    }
    let line_text = match command(plan, port) {
        Ok(l) => l,
        Err(e) => return done(Outcome::Failed(e), String::new(), None),
    };
    let mut cmd = start(shell, &line_text);
    cmd.current_dir(crate::place::plain(&plan.cwd)).envs(plan.env.iter().cloned()).envs(extra.iter().cloned()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Its own group, so that stopping it stops what it started too: the compiler, esptool, avrdude.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return done(Outcome::Missing(format!("{}: {e}", shell.program)), String::new(), None),
    };
    let (tx, rx) = mpsc::channel::<String>();
    let pipes: Vec<Box<dyn Read + Send>> = vec![Box::new(child.stdout.take().expect("piped")), Box::new(child.stderr.take().expect("piped"))];
    let readers: Vec<_> = pipes.into_iter().map(|p| {
        let tx = tx.clone();
        std::thread::spawn(move || {
            // Progress bars end their pieces with \r: each piece is a line here.
            let mut r = BufReader::new(p);
            let mut buf = vec![];
            while r.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
                for piece in String::from_utf8_lossy(&buf).split('\r').map(|s| s.trim_end_matches('\n')).filter(|s| !s.trim().is_empty()) {
                    if tx.send(piece.to_string()).is_err() {
                        return;
                    }
                }
                buf.clear();
            }
        })
    }).collect();
    drop(tx);
    let mut output = String::new();
    let mut ended: Option<Outcome> = None;
    let status = loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(l) => {
                line(&l);
                output.push_str(&l);
                output.push('\n');
            }
            Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {}
        }
        if ended.is_none() && stop.load(Ordering::Relaxed) {
            ended = Some(Outcome::Stopped);
            end(&mut child);
        } else if ended.is_none() && began.elapsed() > limit {
            ended = Some(Outcome::TooLong(limit));
            end(&mut child);
        }
        if let Ok(Some(s)) = child.try_wait() {
            break s;
        }
    };
    for r in readers {
        // A grandchild that keeps the pipe open is not waited for after a stop.
        if ended.is_none() {
            let _ = r.join();
        }
    }
    while let Ok(l) = rx.try_recv() {
        line(&l);
        output.push_str(&l);
        output.push('\n');
    }
    let used = port.map(String::from).or_else(|| port_in(&output));
    let there = used.as_ref().is_some_and(|p| boards.contains(p));
    let outcome = ended.unwrap_or_else(|| judge(status.code(), &output, there));
    done(outcome, output, used)
}

/// Ends a program that was started in a group of its own, with all that it started.
pub(crate) fn end(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill").args(["-TERM", "--", &format!("-{}", child.id())]).status();
        std::thread::sleep(Duration::from_millis(200));
        let _ = Command::new("kill").args(["-KILL", "--", &format!("-{}", child.id())]).stderr(Stdio::null()).status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    let _ = child.kill();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn success_is_only_the_tools_own_sign() {
        let esp = "Connecting....\nChip is ESP32-D0WD-V3\nWriting at 0x00010000... (100 %)\nWrote 215040 bytes (110321 compressed) at 0x00010000 in 2.6 seconds\nHash of data verified.\n\nLeaving...\nHard resetting via RTS pin...";
        assert_eq!(judge(Some(0), esp, true), Outcome::Uploaded { sign: "Hash of data verified.".into() });
        assert_eq!(judge(Some(0), "avrdude: 924 bytes of flash verified\n\navrdude done.  Thank you.", true), Outcome::Uploaded { sign: "avrdude: 924 bytes of flash verified".into() });
        // A build alone says [SUCCESS] too: that is not an upload.
        assert_eq!(judge(Some(0), "Building in release mode\nRAM: 9.2%\n========== [SUCCESS] Took 2.10 seconds ==========", true), Outcome::NotChecked);
        assert!(judge(Some(0), "Configuring upload protocol...\nUploading .pio/build/pico/firmware.elf\n========== [SUCCESS] Took 6.1 seconds ==========", true).good());
        assert_eq!(judge(Some(0), "", true), Outcome::NotChecked);
        assert!(!Outcome::NotChecked.good() && Outcome::NotChecked.watch());
        assert!(judge(Some(0), "Loading into Flash:   [==============================]  100%\nVerifying Flash:      [==============================]  100%\n  OK\n\nThe device was rebooted to start the application.", true).good());
    }

    #[test]
    fn failures_are_told_apart() {
        let busy = "A fatal error occurred: Could not open /dev/ttyUSB0, the port is busy or doesn't exist.\n([Errno 16] could not open port /dev/ttyUSB0: [Errno 16] Device or resource busy: '/dev/ttyUSB0')";
        assert!(matches!(judge(Some(2), busy, true), Outcome::PortBusy(_)));
        assert!(matches!(judge(Some(2), "A fatal error occurred: Could not open /dev/ttyUSB0, the port is busy or doesn't exist.", false), Outcome::NoBoard(_)));
        assert!(matches!(judge(Some(2), "A fatal error occurred: Failed to connect to ESP32: No serial data received.", true), Outcome::NoBoard(_)));
        assert!(matches!(judge(Some(1), "avrdude: stk500_recv(): programmer is not responding\navrdude: stk500_getsync() attempt 10 of 10: not in sync: resp=0x00", false), Outcome::NoBoard(_)));
        assert!(matches!(judge(Some(1), "Error: No connected probes were found.", false), Outcome::NoBoard(_)));
        assert!(matches!(judge(Some(1), "could not open port 'COM3': PermissionError(13, 'Access is denied.', None, 5)", true), Outcome::PortBusy(_)));
        assert!(matches!(judge(Some(1), "could not open port /dev/ttyACM0: [Errno 13] Permission denied: '/dev/ttyACM0'", true), Outcome::NotAllowed(_)));
        let build = "Compiling .pio/build/uno/src/main.cpp.o\nsrc/main.cpp: In function 'void loop()':\nsrc/main.cpp:9:1: error: expected ';' before '}' token\n*** [.pio/build/uno/src/main.cpp.o] Error 1\n========== [FAILED] Took 1.2 seconds ==========";
        assert_eq!(judge(Some(1), build, true), Outcome::BuildFailed("src/main.cpp:9:1: error: expected ';' before '}' token".into()));
        assert!(matches!(judge(Some(127), "sh: 1: pio: not found", true), Outcome::Missing(_)));
        assert_eq!(judge(Some(3), "something odd\n=====", true), Outcome::Failed("something odd".into()));
        for o in [judge(Some(1), build, true), Outcome::Stopped, Outcome::TooLong(Duration::from_secs(600))] {
            assert!(!o.good() && !o.watch(), "{o:?}");
        }
    }

    #[test]
    fn a_line_with_quotes_reaches_the_shell_as_it_stands() {
        let o = start(&Shell::plain(), "echo \"a  b\"&& echo c").output().unwrap();
        // cmd writes the quotes too, and sh takes them off.
        let want = if cfg!(windows) { ["\"a  b\"", "c"] } else { ["a  b", "c"] };
        assert_eq!(String::from_utf8_lossy(&o.stdout).lines().collect::<Vec<_>>(), want);
    }

    #[test]
    fn the_port_goes_where_each_tool_takes_it() {
        let p = |tool, command: &str| Plan { tool, task: String::new(), command: command.into(), cwd: PathBuf::new(), env: vec![], speed: 115_200, speed_from: None, warning: None };
        assert_eq!(command(&p(Tool::PlatformIo, "pio run --target upload"), Some("/dev/ttyACM0")).unwrap(), "pio run --target upload --upload-port /dev/ttyACM0");
        assert_eq!(command(&p(Tool::EspIdf, "idf.py flash"), Some("COM4")).unwrap(), "idf.py -p COM4 flash");
        assert_eq!(command(&p(Tool::Arduino, "arduino-cli compile --upload"), Some("/dev/cu.usbmodem1101")).unwrap(), "arduino-cli compile --upload -p /dev/cu.usbmodem1101");
        assert_eq!(command(&p(Tool::West, "west flash"), Some("/dev/ttyACM0")).unwrap(), "west flash");
        assert_eq!(command(&p(Tool::PlatformIo, "pio run --target upload"), None).unwrap(), "pio run --target upload");
        assert!(command(&p(Tool::PlatformIo, "pio run"), Some("/dev/x; rm -rf ~")).is_err());
    }

    #[test]
    fn the_port_is_read_from_what_the_tool_printed() {
        assert_eq!(port_in("Looking for upload port...\nAuto-detected: /dev/ttyUSB0\nUploading"), Some("/dev/ttyUSB0".into()));
        assert_eq!(port_in("esptool.py v4.7.0\nSerial port COM5\nConnecting...."), Some("COM5".into()));
        assert_eq!(port_in("Serial port probing"), None);
        assert_eq!(pick(Some("/dev/a"), &["/dev/b".into()]), Some("/dev/a".into()));
        assert_eq!(pick(None, &["/dev/b".into()]), Some("/dev/b".into()));
        assert_eq!(pick(None, &["/dev/b".into(), "/dev/c".into()]), None);
    }
}

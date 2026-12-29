//! The child process and its pseudoterminal: alacritty's, with the edges it leaves to the caller
//! filled in. Those are finding the program, keeping the last output, and ending a stubborn child.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite, Options, Shell};
use polling::{Event, PollMode, Poller};

use crate::TermConfig;

pub(crate) struct ChildPty {
    inner: tty::Pty,
    reaped: bool,
    /// Keeping the child's side open too means the kernel never reports a hang-up while the child
    /// still runs, so a child that closes its output does not make the reader spin. Not on macOS,
    /// where the exit of the child revokes the terminal anyway.
    #[cfg(target_os = "linux")]
    _child_side: std::os::fd::OwnedFd,
    /// Output that arrived after the child ended.
    #[cfg(windows)]
    tail: std::collections::VecDeque<u8>,
}

impl ChildPty {
    pub fn pid(&self) -> Option<u32> {
        #[cfg(unix)]
        return Some(self.inner.child().id());
        #[cfg(windows)]
        return self.inner.child_watcher().pid().map(|p| p.get());
    }
}

/// Starts the child. Every mistake in the configuration is an error here, never a silent default.
pub(crate) fn spawn(config: &TermConfig, size: WindowSize) -> Result<ChildPty, String> {
    let options = options(config)?;
    let name = options.1;
    // alacritty asserts where the system refuses a pseudoterminal. That is an error, not a crash.
    let opened = std::panic::catch_unwind(|| open(&options.0, size));
    opened
        .unwrap_or_else(|_| Err(io::Error::other("the system refused a terminal")))
        .map_err(|e| format!("could not start {name}: {e}"))
}

#[cfg(target_os = "linux")]
fn open(options: &Options, size: WindowSize) -> io::Result<ChildPty> {
    use tty::ToWinsize;
    let pair = rustix_openpty::openpty(None, Some(&size.to_winsize()))?;
    let child_side = pair.user.try_clone()?;
    let inner = tty::from_fd(options, 0, pair.controller, pair.user)?;
    Ok(ChildPty { inner, reaped: false, _child_side: child_side })
}

#[cfg(not(target_os = "linux"))]
fn open(options: &Options, size: WindowSize) -> io::Result<ChildPty> {
    // A process can be told to ignore Ctrl+C, and its children inherit that. An app started from a tool that did it
    // would give the person a terminal in which nothing can be stopped.
    // SAFETY: a plain system call. Without a handler it only switches that one setting off.
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0);
    }
    Ok(ChildPty {
        inner: tty::new(options, size, 0)?,
        reaped: false,
        #[cfg(windows)]
        tail: Default::default(),
    })
}

fn options(config: &TermConfig) -> Result<(Options, String), String> {
    for (what, text) in config
        .program
        .iter()
        .map(|p| ("the program name", p))
        .chain(config.args.iter().map(|a| ("an argument", a)))
        .chain(config.env.iter().flat_map(|(k, v)| [("an environment name", k), ("an environment value", v)]))
    {
        if text.contains('\0') {
            return Err(format!("{what} has a zero byte in it: {text:?}"));
        }
    }
    if let Some((key, _)) = config.env.iter().find(|(k, _)| k.is_empty() || k.contains('=')) {
        return Err(format!("{key:?} is not a name an environment variable can have"));
    }
    if let Some(dir) = config.cwd.as_ref().filter(|d| !d.is_dir()) {
        return Err(format!("the folder {} does not exist", dir.display()));
    }
    if config.program.as_deref().is_some_and(|p| p.trim().is_empty()) {
        return Err("the program name is empty".into());
    }
    #[cfg(not(windows))]
    let shell = shell(config)?;
    #[cfg(windows)]
    let (shell, escape_args) = shell(config)?;
    let name = match &config.program {
        Some(program) => program.clone(),
        None => "the shell".into(),
    };
    let mut env = std::collections::HashMap::from([
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".into(), "truecolor".into()),
        ("TERM_PROGRAM".into(), "Kernel".into()),
    ]);
    // An app started from the Dock has no locale, and then programs print question marks for
    // everything outside ASCII.
    if cfg!(unix) && ["LC_ALL", "LC_CTYPE", "LANG"].iter().all(|k| std::env::var_os(k).is_none()) {
        let utf8 = if cfg!(target_os = "macos") { "UTF-8" } else { "C.UTF-8" };
        env.insert("LC_CTYPE".into(), utf8.into());
    }
    env.extend(config.env.iter().cloned());
    let options = Options {
        shell,
        working_directory: config.cwd.as_deref().map(plain_folder),
        drain_on_exit: true,
        env,
        #[cfg(windows)]
        escape_args,
    };
    Ok((options, name))
}

/// cmd.exe refuses to start in a `\\?\C:\x` folder, which is what `canonicalize` returns on Windows.
fn plain_folder(dir: &Path) -> PathBuf {
    match dir.to_str().and_then(|d| d.strip_prefix(r"\\?\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => dir.to_path_buf(),
    }
}

/// The arguments of `cmd /s /c LINE` as cmd reads them: the line as it stands, in the two quotes that /s takes off. cmd does
/// not know the `\"` that is written for a quote in an argument of other programs. None when it is not such a call.
#[cfg(any(windows, test))]
fn cmd_line(program: &Path, args: &[String]) -> Option<Vec<String>> {
    let (line, flags) = args.split_last()?;
    let is = |flag: &String, name: &str| flag.eq_ignore_ascii_case(name);
    let cmd = program.file_stem().is_some_and(|n| n.eq_ignore_ascii_case("cmd"));
    let plain = flags.iter().all(|f| f.starts_with('/') && !f.contains([' ', '\t', '"']));
    if !cmd || !plain || !flags.iter().any(|f| is(f, "/s")) || !flags.last().is_some_and(|f| is(f, "/c")) {
        return None;
    }
    Some(flags.iter().cloned().chain([format!("\"{line}\"")]).collect())
}

#[cfg(unix)]
fn shell(config: &TermConfig) -> Result<Option<Shell>, String> {
    Ok(match &config.program {
        Some(program) => Some(Shell::new(program.clone(), config.args.clone())),
        None if config.args.is_empty() => None,
        None => {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
            Some(Shell::new(shell, config.args.clone()))
        }
    })
}

/// The program to start, and whether its arguments still need the quotes of Windows.
#[cfg(windows)]
fn shell(config: &TermConfig) -> Result<(Option<Shell>, bool), String> {
    let set = |name: &str| config.env.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.into());
    let path = set("PATH").or_else(|| std::env::var_os("PATH")).unwrap_or_default();
    let found = match &config.program {
        Some(program) => {
            find(program, &path, config.cwd.as_deref()).ok_or_else(|| format!("could not start {program}: no such program on the PATH"))?
        }
        None => ["pwsh", "powershell", "cmd"]
            .iter()
            .find_map(|name| find(name, &path, None))
            .ok_or("no shell found: looked for pwsh, powershell and cmd on the PATH")?,
    };
    let is_script = found.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    // Windows hands a script's command line to cmd.exe, which would run what follows one of these.
    if let Some(arg) = config.args.iter().find(|a| is_script && a.contains(['"', '%', '&', '|', '<', '>', '^', '\n'])) {
        return Err(format!("cannot safely pass {arg:?} to the script {}", found.display()));
    }
    // alacritty joins the command line and leaves the program unquoted, so a folder such as
    // "Program Files" would be cut at the space.
    let line = cmd_line(&found, &config.args);
    let escape = line.is_none();
    Ok((Some(Shell::new(format!("\"{}\"", found.display()), line.unwrap_or_else(|| config.args.clone()))), escape))
}

/// Looks a program up as the Windows shell does, with the usual endings. A relative path starts in the folder the
/// program will run in, as on the other systems.
#[cfg(windows)]
fn find(program: &str, path: &std::ffi::OsStr, cwd: Option<&Path>) -> Option<PathBuf> {
    let program = program.trim_matches('"');
    let ends = |base: PathBuf| {
        let has_ending = base.extension().is_some();
        let with = |e: &str| PathBuf::from(format!("{}.{e}", base.display()));
        let tries = ["exe", "com", "cmd", "bat"].map(with);
        has_ending.then(|| base.clone()).into_iter().chain(tries).find(|p| p.is_file())
    };
    if program.contains(['/', '\\', ':']) {
        let program = PathBuf::from(program.replace('/', "\\"));
        return ends(cwd.map_or(program.clone(), |dir| plain_folder(dir).join(&program)));
    }
    std::env::split_paths(path).filter(|dir| !dir.as_os_str().is_empty()).find_map(|dir| ends(dir.join(program)))
}

impl EventedReadWrite for ChildPty {
    type Reader = Self;
    type Writer = <tty::Pty as EventedReadWrite>::Writer;

    unsafe fn register(&mut self, poll: &Arc<Poller>, event: Event, mode: PollMode) -> io::Result<()> {
        // SAFETY: the caller keeps our promise: the reader deregisters before it lets go of this.
        unsafe { self.inner.register(poll, event, mode) }
    }

    fn reregister(&mut self, poll: &Arc<Poller>, event: Event, mode: PollMode) -> io::Result<()> {
        self.inner.reregister(poll, event, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.inner.deregister(poll)
    }

    fn reader(&mut self) -> &mut Self {
        self
    }

    fn writer(&mut self) -> &mut Self::Writer {
        self.inner.writer()
    }
}

impl Read for ChildPty {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(windows)]
        if !self.tail.is_empty() {
            return self.tail.read(buf);
        }
        self.inner.reader().read(buf)
    }
}

impl EventedPty for ChildPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        let event = self.inner.next_child_event();
        if event.is_some() {
            self.reaped = true;
            #[cfg(windows)]
            self.read_tail();
        }
        event
    }
}

impl OnResize for ChildPty {
    fn on_resize(&mut self, size: WindowSize) {
        self.inner.on_resize(size);
    }
}

#[cfg(windows)]
impl ChildPty {
    /// On Windows the console host draws a little after the program wrote, so the end of the child
    /// can overtake its last output. Wait until the host has been quiet for a moment.
    fn read_tail(&mut self) {
        use std::time::{Duration, Instant};
        // The reader takes this much in its one last read.
        const KEEP: usize = 1024 * 1024;
        let (begun, mut last) = (Instant::now(), Instant::now());
        let mut buf = [0u8; 16 * 1024];
        while last.elapsed() < Duration::from_millis(60) && begun.elapsed() < Duration::from_secs(2) {
            match self.inner.reader().read(&mut buf) {
                Ok(0) | Err(_) => std::thread::sleep(Duration::from_millis(5)),
                Ok(n) => {
                    self.tail.extend(&buf[..n]);
                    let over = self.tail.len().saturating_sub(KEEP);
                    self.tail.drain(..over);
                    last = Instant::now();
                }
            }
        }
        // One piece, so that one read can take it all.
        self.tail.make_contiguous();
    }
}

impl Drop for ChildPty {
    /// alacritty asks the child to hang up and then waits for ever. A child that ignores that
    /// would keep this thread and itself, so make sure it is gone first.
    #[cfg(unix)]
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        use std::time::{Duration, Instant};
        if self.reaped {
            return;
        }
        let child = self.inner.child().id() as libc::pid_t;
        // SAFETY: plain system calls. The child is not reaped yet, so its number is still its own.
        unsafe {
            let front = libc::tcgetpgrp(self.inner.file().as_raw_fd());
            let to_groups = |signal| {
                libc::kill(-child, signal);
                if front > 1 && front != child {
                    libc::kill(-front, signal);
                }
            };
            to_groups(libc::SIGHUP);
            // A stopped program hears nothing until it continues.
            to_groups(libc::SIGCONT);
            let begun = Instant::now();
            loop {
                let mut info: libc::siginfo_t = std::mem::zeroed();
                let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
                let asked = libc::waitid(libc::P_PID, child as libc::id_t, &mut info, flags);
                if asked != 0 || info.si_pid() != 0 {
                    return;
                }
                if begun.elapsed() > Duration::from_millis(250) {
                    to_groups(libc::SIGKILL);
                    return;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    /// Closing the console ends everything attached to it, but a program may refuse that for five
    /// seconds. Ending the shell first keeps it short.
    #[cfg(windows)]
    fn drop(&mut self) {
        if !self.reaped {
            // SAFETY: alacritty keeps the process handle open for as long as `inner` lives.
            unsafe {
                windows_sys::Win32::System::Threading::TerminateProcess(self.inner.child_watcher().raw_handle(), 1);
            }
        }
    }
}

/// The folder a process is working in, where the system says.
#[cfg(target_os = "linux")]
pub(crate) fn working_folder(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "macos")]
pub(crate) fn working_folder(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: the kernel fills at most the size we pass, and a short answer is refused below.
    unsafe {
        let mut info: libc::proc_vnodepathinfo = std::mem::zeroed();
        let size = std::mem::size_of_val(&info) as libc::c_int;
        let ptr = (&raw mut info).cast();
        if libc::proc_pidinfo(pid as libc::c_int, libc::PROC_PIDVNODEPATHINFO, 0, ptr, size) != size {
            return None;
        }
        let path = std::slice::from_raw_parts((&raw const info.pvi_cdir.vip_path).cast::<u8>(), 1024);
        let end = path.iter().position(|b| *b == 0)?;
        (end > 0).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(&path[..end])))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn working_folder(_pid: u32) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_for_cmd_keeps_its_quotes() {
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let line = r#"pio run -e "my board" -d C:\a\"#;
        assert_eq!(cmd_line(Path::new("cmd.exe"), &words(&["/d", "/s", "/c", line])), Some(words(&["/d", "/s", "/c", &format!("\"{line}\"")])));
        // Without /s cmd has other rules for quotes, and other programs read their arguments as always.
        for (program, args) in [("cmd.exe", vec!["/c", line]), ("cmd", vec!["/s", "/k", line]), ("cmd", vec![]), ("sh.exe", vec!["/s", "/c", line])] {
            assert_eq!(cmd_line(Path::new(program), &words(&args)), None, "{program} {args:?}");
        }
    }
}

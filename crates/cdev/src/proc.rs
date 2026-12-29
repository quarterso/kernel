//! Child processes that cannot outlive their owner, and reading their output line by line.

use std::io::{self, Read, Write};
use std::ffi::OsString;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// A line with no end is cut here, so a program that prints forever without a newline still shows up.
const LONGEST_LINE: usize = 64 * 1024;

/// What runs now: the number of each child, and what ends its Linux side.
static LIVE: Mutex<Vec<(u32, Option<(OsString, Vec<OsString>)>)>> = Mutex::new(Vec::new());

/// Ends all that runs. For an app that is about to close: its threads end without letting go of anything.
pub fn end_all() {
    let all = std::mem::take(&mut *LIVE.lock().unwrap_or_else(PoisonError::into_inner));
    for (_id, stop) in all {
        if let Some((program, args)) = stop {
            let _ = quiet(Command::new(program).args(args)).status();
        }
        #[cfg(unix)]
        if let Ok(pid) = i32::try_from(_id)
            && pid > 1
        {
            // SAFETY: kill only takes numbers. A child that nobody waited for keeps its number, so it is still ours.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
    }
}

/// A child and everything it started. Dropping it ends them all.
pub struct Group {
    pub child: Child,
    /// Ends the Linux side when the child is only `wsl.exe`, the messenger.
    stop: Option<Command>,
    exited: bool,
    #[cfg(windows)]
    job: job::Job,
}

impl Group {
    pub fn spawn(mut cmd: Command, stop: Option<Command>) -> io::Result<Group> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // Without this a window app flashes a black console for every tool it runs.
            cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        let child = cmd.spawn()?;
        let words = stop.as_ref().map(|s| (s.get_program().to_os_string(), s.get_args().map(OsString::from).collect()));
        LIVE.lock().unwrap_or_else(PoisonError::into_inner).push((child.id(), words));
        Ok(Group {
            #[cfg(windows)]
            job: job::Job::holding(&child),
            child,
            stop,
            exited: false,
        })
    }

    /// The exit code and the signal that ended it, once it has ended.
    pub fn ended(&mut self) -> Option<(i32, Option<i32>)> {
        let status = self.child.try_wait().ok()??;
        self.exited = true;
        self.forget();
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            if let Some(signal) = status.signal() {
                // The number a shell would show for it.
                return Some((128 + signal, Some(signal)));
            }
        }
        Some((status.code().unwrap_or(-1), None))
    }

    /// Its number may go to another program from now on.
    fn forget(&self) {
        LIVE.lock().unwrap_or_else(PoisonError::into_inner).retain(|l| l.0 != self.child.id());
    }

    /// Waits up to `limit`. True when it ended by itself.
    pub fn wait(&mut self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while self.ended().is_none() {
            if Instant::now() > until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }

    pub fn kill(&mut self) {
        if !self.exited
            && let Some(mut stop) = self.stop.take()
        {
            let _ = quiet(&mut stop).status();
        }
        #[cfg(unix)]
        if let Ok(pid) = i32::try_from(self.child.id())
            && pid > 1
        {
            // SAFETY: kill only takes numbers. The minus sign means the whole group, which Group::spawn made.
            unsafe { libc::kill(-pid, libc::SIGKILL) };
        }
        #[cfg(windows)]
        self.job.end();
        let _ = self.child.kill();
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        self.forget();
        self.kill();
        let _ = self.child.wait();
    }
}

/// No input, no output, no window.
pub fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::*;

    /// A Windows job object. Windows ends every process in it when the last handle closes, even if we crash.
    pub struct Job(HANDLE);

    // SAFETY: a job handle is a number the kernel checks. Any thread may use it.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn holding(child: &std::process::Child) -> Job {
            // SAFETY: plain Win32 calls with a zeroed struct of the size we pass. A null job is checked before use.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if !job.is_null() {
                    let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                    SetInformationJobObject(
                        job,
                        JobObjectExtendedLimitInformation,
                        (&raw const info).cast(),
                        size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                    );
                    AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE);
                }
                Job(job)
            }
        }

        pub fn end(&self) {
            if !self.0.is_null() {
                // SAFETY: the handle is open until drop.
                unsafe { TerminateJobObject(self.0, 1) };
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: closed once, here.
                unsafe { CloseHandle(self.0) };
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Out,
    Err,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    pub code: i32,
    pub signal: Option<i32>,
    pub cancelled: bool,
}

/// Runs to the end, handing over each line as it comes. With `merge` both streams share one pipe, so the order is
/// the true one and every line counts as `Out`.
pub fn run(
    ready: crate::wsl::Ready,
    stdin: &str,
    merge: bool,
    cancel: &AtomicBool,
    on_line: &mut dyn FnMut(Stream, &str),
) -> io::Result<Ended> {
    let crate::wsl::Ready { mut cmd, stop } = ready;
    cmd.stdin(if stdin.is_empty() {
        Stdio::null()
    } else {
        Stdio::piped()
    });
    let (sender, lines) = mpsc::sync_channel(1024);
    let mut group = if merge {
        let (reader, writer) = io::pipe()?;
        cmd.stdout(writer.try_clone()?).stderr(writer);
        read_lines(reader, Stream::Out, sender);
        // `cmd` holds the write end. It moves into spawn and is dropped there, or the reader would never finish.
        Group::spawn(cmd, stop)?
    } else {
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut group = Group::spawn(cmd, stop)?;
        if let Some(out) = group.child.stdout.take() {
            read_lines(out, Stream::Out, sender.clone());
        }
        if let Some(err) = group.child.stderr.take() {
            read_lines(err, Stream::Err, sender);
        }
        group
    };
    if let Some(mut input) = group.child.stdin.take() {
        let text = stdin.as_bytes().to_vec();
        // A program that never reads its input would block us here, so a thread does the writing.
        std::thread::spawn(move || {
            let _ = input.write_all(&text);
        });
    }

    let mut cancelled = false;
    let mut quiet_since: Option<Instant> = None;
    loop {
        if !cancelled && cancel.load(Ordering::Relaxed) {
            cancelled = true;
            group.kill();
        }
        match lines.recv_timeout(Duration::from_millis(40)) {
            Ok((stream, line)) => {
                quiet_since = None;
                on_line(stream, &line);
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                // Something it left in the background may hold the pipe open. Do not wait for that.
                if group.ended().is_some()
                    && quiet_since.get_or_insert_with(Instant::now).elapsed()
                        > Duration::from_millis(400)
                {
                    break;
                }
            }
        }
    }
    loop {
        if let Some((code, signal)) = group.ended() {
            return Ok(Ended {
                code,
                signal,
                cancelled,
            });
        }
        if !cancelled && cancel.load(Ordering::Relaxed) {
            cancelled = true;
            group.kill();
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Runs a quick tool and keeps its output byte for byte. The text is the error stream.
pub fn capture(
    ready: crate::wsl::Ready,
    stdin: &str,
    limit: Duration,
) -> io::Result<(i32, Vec<u8>, String)> {
    let crate::wsl::Ready { mut cmd, stop } = ready;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut group = Group::spawn(cmd, stop)?;
    if let Some(mut input) = group.child.stdin.take() {
        let text = stdin.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = input.write_all(&text);
        });
    }
    let out = read_all(group.child.stdout.take());
    let err = read_all(group.child.stderr.take());
    if !group.wait(limit) {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "it took too long"));
    }
    let code = group.ended().map_or(-1, |(code, _)| code);
    let out = out.recv_timeout(limit).unwrap_or_default();
    let err = err.recv_timeout(limit).unwrap_or_default();
    Ok((code, out, String::from_utf8_lossy(&err).into_owned()))
}

fn read_all(from: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (sender, all) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut from) = from {
            let _ = from.read_to_end(&mut bytes);
        }
        let _ = sender.send(bytes);
    });
    all
}

fn read_lines(
    mut from: impl Read + Send + 'static,
    stream: Stream,
    to: SyncSender<(Stream, String)>,
) {
    std::thread::spawn(move || {
        let mut held: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 8192];
        while let Ok(n) = from.read(&mut chunk) {
            if n == 0 {
                break;
            }
            held.extend_from_slice(&chunk[..n]);
            let mut start = 0;
            while let Some(end) = held[start..]
                .iter()
                .position(|&b| b == b'\n')
                .map(|i| start + i)
            {
                if to.send((stream, text(&held[start..end]))).is_err() {
                    return;
                }
                start = end + 1;
            }
            held.drain(..start);
            if held.len() > LONGEST_LINE {
                let cut = whole(&held);
                if to.send((stream, text(&held[..cut]))).is_err() {
                    return;
                }
                held.drain(..cut);
            }
        }
        if !held.is_empty() {
            let _ = to.send((stream, text(&held)));
        }
    });
}

/// How much of `bytes` is whole letters. A UTF-8 letter is up to 4 bytes, and a cut must not fall inside one.
fn whole(bytes: &[u8]) -> usize {
    let n = bytes.len();
    for back in 1..=n.min(4) {
        let byte = bytes[n - back];
        // 10xxxxxx carries a letter on. Anything else begins one and says how long it is.
        if byte & 0xC0 != 0x80 {
            let needs = match byte {
                0xF0.. => 4,
                0xE0.. => 3,
                0xC0.. => 2,
                _ => 1,
            };
            return if needs > back { n - back } else { n };
        }
    }
    n
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.strip_suffix(b"\r").unwrap_or(bytes)).into_owned()
}

/// Output kept for later, up to a limit, so a program that prints forever does not fill memory.
#[derive(Default)]
pub struct Kept {
    pub text: String,
    full: bool,
}

impl Kept {
    const LIMIT: usize = 4 * 1024 * 1024;

    pub fn push(&mut self, line: &str) {
        if self.full {
            return;
        }
        if self.text.len() + line.len() > Self::LIMIT {
            self.full = true;
            self.text
                .push_str("[the rest of the output was not kept]\n");
            return;
        }
        self.text.push_str(line);
        self.text.push('\n');
    }
}

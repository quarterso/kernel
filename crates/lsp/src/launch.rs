//! Starting a server as a child process and making sure it ends, with everything it started.

use std::io::Read;
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use crate::paths::{PathMap, split_wsl};
use crate::servers::usual_folders;

pub struct Server {
    child: Child,
    /// Windows ends every process in the job when this is dropped, also if the app crashes.
    #[cfg(windows)]
    job: Option<job::Job>,
    /// The distribution, and the server's process id in it once it has said it.
    wsl: Option<(String, Option<u32>)>,
}

pub struct Pipes {
    pub stdin: ChildStdin,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
}

/// Printed on stderr by the WSL start script, with the server's process id after it.
pub const WSL_PID: &str = "quarter-lsp-pid:";

/// Runs inside WSL, as `sh -lc SCRIPT program args`. A login shell sets the person's PATH, and the
/// program's own folder goes in front because `node` is usually next to the servers that need it.
const WSL_START: &str = r#"echo "quarter-lsp-pid:$$" >&2; PATH="${0%/*}:$PATH"; export PATH; exec "$0" "$@""#;

impl Server {
    pub fn start(program: &Path, args: &[String], root: &Path) -> Result<(Server, Pipes), String> {
        let name = program.to_string_lossy();
        let wsl = split_wsl(&name).filter(|_| cfg!(windows));
        let mut command = match &wsl {
            Some((distro, share, linux)) => {
                let mut command = Command::new("wsl.exe");
                let root = PathMap::Wsl { share: share.clone() }.to_server(root);
                command.args(["-d", distro, "--cd", &root, "--exec", "/bin/sh", "-lc", WSL_START, linux]);
                command
            }
            None => {
                let mut command = Command::new(program);
                command.current_dir(root).env("PATH", path_for(program));
                command
            }
        };
        command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        quiet(&mut command);
        let mut child = command.spawn().map_err(|why| format!("{name} did not start: {why}"))?;
        #[cfg(windows)]
        let job = job::Job::with(&child);
        match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
            (Some(stdin), Some(stdout), Some(stderr)) => {
                let server = Server {
                    child,
                    #[cfg(windows)]
                    job,
                    wsl: wsl.map(|(distro, _, _)| (distro, None)),
                };
                Ok((server, Pipes { stdin, stdout, stderr }))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                Err(format!("{name} did not start: no pipes"))
            }
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn set_wsl_pid(&mut self, pid: u32) {
        if let Some((_, known)) = &mut self.wsl {
            *known = Some(pid);
        }
    }

    /// Ends the server and what it started. Does not wait.
    pub fn kill(&mut self) {
        // Ending wsl.exe does not always end the Linux program behind it, so ask Linux as well.
        if let Some((distro, Some(pid))) = &self.wsl {
            let mut command = Command::new("wsl.exe");
            command.args(["-d", distro, "--exec", "/bin/kill", "-9", &pid.to_string()]);
            command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            quiet(&mut command);
            let _ = command.spawn();
        }
        #[cfg(unix)]
        // The child leads its own process group and has not been waited for, so the number is still
        // its own.
        // SAFETY: a plain system call with no memory involved.
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        // A `.cmd` from npm starts node as a child of its own. The job takes both.
        #[cfg(windows)]
        drop(self.job.take());
        let _ = self.child.kill();
    }

    /// Call after the server closed its output. Sweeps up what is left and says how it ended.
    pub fn finish(&mut self) -> String {
        // It closed its output to exit, so give it a moment: "signal 11" says more than our own kill.
        let until = Instant::now() + Duration::from_millis(500);
        while !self.exited() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.kill();
        match self.child.wait() {
            Ok(status) => status.to_string(),
            Err(why) => why.to_string(),
        }
    }

    /// Asks without collecting the exit status, so on Unix the process group stays ours to end.
    #[cfg(unix)]
    fn exited(&self) -> bool {
        // SAFETY: `info` is plain data that may be all zeros, and the call only writes to it.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let flags = libc::WEXITED | libc::WNOHANG | libc::WNOWAIT;
            let done = libc::waitid(libc::P_PID, self.child.id() as libc::id_t, &mut info, flags);
            done != 0 || info.si_pid() != 0
        }
    }

    #[cfg(windows)]
    fn exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // After `finish` the child is already collected, and std then does nothing for these.
        if let Ok(None) = self.child.try_wait() {
            self.kill();
            let _ = self.child.wait();
        }
    }
}

/// No console window on Windows; its own process group elsewhere, so it can be ended as a whole.
fn quiet(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
}

fn path_for(program: &Path) -> std::ffi::OsString {
    let now = std::env::var_os("PATH").unwrap_or_default();
    let folders = program.parent().map(Path::to_path_buf).into_iter();
    let folders = folders.chain(std::env::split_paths(&now)).chain(usual_folders());
    std::env::join_paths(folders).unwrap_or(now)
}

/// Runs a short command and gives its output, or `None` if it fails or takes too long.
pub fn output(mut command: Command, limit: Duration) -> Option<String> {
    quiet(&mut command);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    let bytes = receive.recv_timeout(limit).ok();
    let _ = child.kill();
    let _ = child.wait();
    bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(windows)]
mod job {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };

    pub struct Job(HANDLE);

    // SAFETY: a job handle may be used and closed from any thread.
    unsafe impl Send for Job {}

    impl Job {
        pub fn with(child: &std::process::Child) -> Option<Job> {
            // SAFETY: the handles are live for the calls, and `limits` is plain data of the size we pass.
            unsafe {
                let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if handle.is_null() {
                    return None;
                }
                let job = Job(handle);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
                let set = SetInformationJobObject(
                    handle,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    size,
                );
                (set != 0 && AssignProcessToJobObject(handle, child.as_raw_handle()) != 0).then_some(job)
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle is ours and closed once.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

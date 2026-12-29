//! `kernel-cli memory-faults`: builds with the compiler's memory checks, runs, and says each fault in plain words with the
//! line. It runs the project's code, so only a folder trusted in the window.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

use quarter_cdev::memory::{Frame, MemReport, MemTool, Program, check, check_project, sanitizer_flags};

use crate::field;

pub const USAGE: &str = "kernel-cli memory-faults FILE.c ... [--repo FOLDER] [-- ARGUMENTS]\nkernel-cli memory-faults --program NAME [--repo FOLDER] [-- ARGUMENTS]   (a make project, built already)\n\nExit 0 no fault on this run, 3 a fault, 5 not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn place(root: &Path, f: &Frame) -> String {
    format!("{}:{} in {}", crate::place::below(root, &f.path).unwrap_or_else(|| f.path.display().to_string()), f.line, f.function)
}

fn say(root: &Path, r: &MemReport) -> (String, i32) {
    let mut t = String::new();
    for f in &r.findings {
        t += &format!("FAIL: {}\n  {}\n", f.title, f.plain);
        for (what, at) in [("at", &f.at), ("the block was made at", &f.allocated_at), ("and freed at", &f.freed_at)] {
            if let Some(a) = at {
                t += &format!("  {what} {}\n", place(root, a));
            }
        }
    }
    t += &format!("{}\n", r.summary);
    let code = if !r.findings.is_empty() {
        3
    } else if !r.ran || !r.clean || !r.missed.is_empty() {
        t += "Not checked.\n";
        5
    } else if r.code != Some(0) {
        t += &format!("Not checked: the program ended with {:?}, so it may not have run to the end.\n", r.code);
        5
    } else {
        t += "Only the lines this run went through were checked.\n";
        0
    };
    (t, code)
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let cut = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let o = field::opts(&args[..cut], &["repo", "program"], &[], USAGE)?;
    let rest: Vec<String> = args.get(cut + 1..).unwrap_or_default().to_vec();
    let repo = o.one("repo")?.unwrap_or(".");
    let root = crate::place::real(repo).map_err(|e| format!("{repo}: {e}"))?;
    let program = o.one("program")?;
    if program.is_some() != o.pos.is_empty() {
        return Err(format!("give C files, or --program of a make project\n\n{USAGE}"));
    }
    crate::run_task::trusted(&root)?;
    let stop = AtomicBool::new(false);
    let at = |path: PathBuf| Program { path, args: rest.clone(), stdin: String::new(), cwd: root.clone() };
    if let Some(p) = program {
        let r = check_project(&root, &at(root.join(p)), &stop, |_| {});
        return Ok(say(&root, &r));
    }
    let mut files = vec![];
    for f in &o.pos {
        let real = crate::place::real(root.join(f)).map_err(|e| format!("{f}: {e}"))?;
        let cpp = !real.extension().is_some_and(|x| x == "c");
        files.push((real, cpp));
    }
    let cpp = files.iter().any(|f| f.1);
    if cpp && files.iter().any(|f| !f.1) {
        return Err("C and C++ files are not mixed here: use a Makefile and --program".into());
    }
    let dir = Temp(std::env::temp_dir().join(format!("kernel-memory-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()))));
    std::fs::create_dir(&dir.0).map_err(|e| e.to_string())?;
    let exe = dir.0.join(format!("checked{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(if cpp { "g++" } else { "gcc" }).args(sanitizer_flags()).arg("-o").arg(&exe).args(files.iter().map(|f| &f.0)).current_dir(&root).output().map_err(|e| format!("the compiler cannot be started: {e}"))?;
    if !built.status.success() {
        return Ok((format!("Not checked: it does not build:\n{}", String::from_utf8_lossy(&built.stderr)), 5));
    }
    let r = check(&at(exe), MemTool::Sanitizers, &stop, |_| {});
    Ok(say(&root, &r))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing was found, but a part was not looked at: that ended with 0.
    #[test]
    fn a_check_of_a_part_only_does_not_end_with_0() {
        let mut r = MemReport { findings: vec![], clean: true, summary: "No memory problems found.".into(), ran: true, code: Some(0), missed: String::new() };
        assert_eq!(say(Path::new("/p"), &r).1, 0);
        r.missed = "Writes past the end of an array were not looked for in lib/libx.a.".into();
        let (text, code) = say(Path::new("/p"), &r);
        assert!(code == 5 && text.contains("Not checked."), "{text}");
    }
}

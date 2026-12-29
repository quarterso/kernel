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

use std::path::Path;
use std::process::Command;
use std::time::Duration;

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

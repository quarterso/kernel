//! `kernel-cli registers` and `read-memory`: the core registers and raw memory of a stopped program, through gdb: at a
//! breakpoint of a program on this computer, in a core file, or behind a GDB server (gdbserver, or a probe's server).
//! gdb is started with no init file and nothing loaded by itself.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::field;

pub const REG_USAGE: &str = "kernel-cli registers ELF (--break PLACE | --core FILE | --server HOST:PORT) [--gdb gdb-multiarch] [--repo FOLDER] [-- ARGUMENTS]\n\n  --break   run the program on this computer to a function or file:line (only in a trusted folder)\n\nExit 0 read, 5 the program was not stopped or gdb could not read, 2 bad input.";
pub const MEM_USAGE: &str = "kernel-cli read-memory ELF ADDRESS --length N (--break PLACE | --core FILE | --server HOST:PORT) [--gdb gdb-multiarch] [--repo FOLDER] [-- ARGUMENTS]\n\n  ADDRESS  0x20000000 or the name of a variable\n\nExit 0 all bytes read, 5 not all, 2 bad input.";

pub fn registers_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(look(args, false))
}
pub fn memory_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(look(args, true))
}

fn plain(s: &str, more: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c))
}

fn look(args: &[String], memory: bool) -> Result<(String, i32), String> {
    let usage = if memory { MEM_USAGE } else { REG_USAGE };
    let cut = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let o = field::opts(&args[..cut], &["break", "core", "server", "gdb", "repo", "length"], &[], usage)?;
    let words = o.files(if memory { 2 } else { 1 }, usage)?;
    let repo = o.one("repo")?.unwrap_or(".");
    let root = crate::place::real(repo).map_err(|e| format!("{repo}: {e}"))?;
    let elf = crate::place::real(root.join(&words[0])).map_err(|e| format!("{}: {e}", words[0]))?;
    let gdb = o.one("gdb")?.unwrap_or("gdb");
    if !["gdb", "gdb-multiarch", "arm-none-eabi-gdb", "riscv64-unknown-elf-gdb", "xtensa-esp32-elf-gdb"].contains(&gdb) {
        return Err(format!("--gdb {gdb} is not a gdb this command starts"));
    }
    let (at, core, server) = (o.one("break")?, o.one("core")?, o.one("server")?);
    if usize::from(at.is_some()) + usize::from(core.is_some()) + usize::from(server.is_some()) != 1 {
        return Err(format!("give --break, --core or --server, one of them\n\n{usage}"));
    }
    let (mut address, mut length) = (String::new(), 0usize);
    if memory {
        length = o.need("length", usage)?.parse().ok().filter(|n| (1..=65536).contains(n)).ok_or("--length is 1 to 65536 bytes")?;
        let a = &words[1];
        address = match a.strip_prefix("0x") {
            Some(h) if !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()) => a.clone(),
            _ if plain(a, "_") && !a.starts_with(|c: char| c.is_ascii_digit()) => format!("(char*)&{a}"),
            _ => return Err(format!("\"{a}\" is not an address (0x...) or a name")),
        };
    }
    let mut c = Command::new(gdb);
    c.args(["-nx", "-q", "-batch", "-iex", "set auto-load off", "-iex", "set debuginfod enabled off", "-ex", "set confirm off", "-ex", "set startup-with-shell off", "-ex", if cfg!(windows) { "set inferior-tty NUL" } else { "set inferior-tty /dev/null" }, "-ex", "set print address on"]);
    if let Some(s) = server {
        let (host, port) = s.rsplit_once(':').ok_or("--server is HOST:PORT")?;
        if !plain(host, ".-_") || port.parse::<u16>().is_err() {
            return Err(format!("--server {s} is not HOST:PORT"));
        }
        c.args(["-ex", &format!("target remote {host}:{port}")]);
    }
    if let Some(place) = at {
        if !plain(place, "_:./") {
            return Err(format!("--break {place} is not a function or file:line"));
        }
        crate::run_task::trusted(&root)?;
        c.args(["-ex", &format!("break {place}"), "-ex", "run"]);
    }
    c.args(["-ex", "echo KBEGIN\\n", "-ex"]);
    c.arg(if memory { format!("x/{length}xb {address}") } else { "info registers".to_string() });
    c.arg("--args").arg(&elf);
    if let Some(core) = core {
        // A core file goes with -core, which must stand before the program's own words.
        let core = crate::place::real(root.join(core)).map_err(|e| format!("{core}: {e}"))?;
        let mut with = Command::new(gdb);
        let mut words: Vec<_> = c.get_args().map(std::ffi::OsStr::to_os_string).collect();
        words.truncate(words.len() - 2);
        with.args(&words[..3]).arg("-batch").args(["-iex", "set auto-load off", "-iex", "set debuginfod enabled off"]).arg(&elf).arg(&core).args(["-ex", "echo KBEGIN\\n", "-ex"]);
        with.arg(if memory { format!("x/{length}xb {address}") } else { "info registers".to_string() });
        c = with;
    } else if at.is_some() {
        c.args(args.get(cut + 1..).unwrap_or_default());
    }
    let out = c.current_dir(&root).stdin(Stdio::null()).output().map_err(|e| format!("{gdb} cannot be started: {e}"))?;
    let (stdout, stderr) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let why = || format!("Not checked: gdb could not read it.\n{}\n{}\n", stdout.trim(), stderr.trim());
    let Some((before, after)) = stdout.split_once("KBEGIN\n") else { return Ok((why(), 5)) };
    if at.is_some() && !before.contains("Breakpoint 1, ") && !before.contains("hit Breakpoint 1") {
        return Ok((format!("Not checked: the program did not stop at {}.\n{}\n", at.unwrap_or_default(), before.trim()), 5));
    }
    let name = Path::new(&elf).file_name().unwrap_or_default().to_string_lossy().into_owned();
    if memory {
        let mut bytes = vec![];
        let mut first = None;
        for line in after.lines() {
            let Some((head, rest)) = line.split_once(":\t") else { continue };
            let Some(a) = head.split_whitespace().next().and_then(|a| a.strip_prefix("0x")).and_then(|a| u64::from_str_radix(a, 16).ok()) else { continue };
            first.get_or_insert(a);
            bytes.extend(rest.split_whitespace().filter_map(|b| b.strip_prefix("0x").and_then(|b| u8::from_str_radix(b, 16).ok())));
        }
        let Some(first) = first else { return Ok((why(), 5)) };
        let mut t = format!("{name}: {} bytes at 0x{first:x}\n", bytes.len());
        for (i, row) in bytes.chunks(16).enumerate() {
            let hex: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
            let text: String = row.iter().map(|&b| if (0x20..0x7f).contains(&b) { b as char } else { '.' }).collect();
            t += &format!("0x{:08x}  {:<47}  {text}\n", first + i as u64 * 16, hex.join(" "));
        }
        if bytes.len() != length {
            t += &format!("Not checked: only {} of {length} bytes could be read. {}\n", bytes.len(), stderr.trim());
            return Ok((t, 5));
        }
        Ok((t, 0))
    } else {
        let registers: Vec<&str> = after.lines().filter(|l| l.split_whitespace().nth(1).is_some_and(|v| v.starts_with("0x") || v.starts_with('['))).collect();
        if !registers.iter().any(|l| matches!(l.split_whitespace().next(), Some("pc" | "rip" | "eip"))) {
            return Ok((why(), 5));
        }
        Ok((format!("{name}: core registers\n{}\n", registers.join("\n")), 0))
    }
}

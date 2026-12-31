//! `kernel-cli probes [--pick SERIAL] [--target NAME] [--with openocd|pyocd|jlink] [--port N] [--start]` (row 36): which debug
//! probes are plugged in, by their USB numbers and names, and the GDB server started on the one that is chosen, by its serial
//! number. The other commands (`chip-debug`, `flash-image`, `rtt` and more) then use its HOST:PORT.
//!
//! Listing reads what the system says of its USB devices and talks to no probe. Two probes that cannot be told apart by a
//! serial number are never chosen between. The server is looked for outside of the project and starts in a folder that is not
//! the project's, so that it reads no configuration of the project.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::field;

pub const USAGE: &str = "kernel-cli probes [--pick SERIAL] [--target NAME] [--with openocd|pyocd|jlink] [--port N] [--start]\n\n  --pick    the serial number of the probe, or the end of it. Not needed with one probe\n  --target  the chip, as the server calls it: stm32f4x for OpenOCD, stm32f407vg for pyOCD, STM32F407VG for J-Link\n  --with    the server (default: jlink for a J-Link, else openocd)\n  --port    where it listens for GDB (default 3333)\n  --start   start it, and wait until it ends. Without it the line is only shown\n\nExit 0 listed or ended well, 3 the server failed, 5 no probe, or more than one and none chosen, 2 bad input.";

/// Where Linux lists its USB devices. `KERNEL_USB_DEVICES` names another place, as in a container.
const LINUX: &str = "/sys/bus/usb/devices";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    JLink,
    StLink,
    CmsisDap,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::JLink => "J-Link",
            Kind::StLink => "ST-LINK",
            Kind::CmsisDap => "CMSIS-DAP",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Usb {
    vendor: u16,
    product: u16,
    name: String,
    serial: String,
}

/// What kind of probe a USB device is. CMSIS-DAP asks each probe to have its name in the product text.
fn kind(u: &Usb) -> Option<Kind> {
    const ST: [u16; 9] = [0x3744, 0x3748, 0x374a, 0x374b, 0x374d, 0x374e, 0x374f, 0x3752, 0x3754];
    match u.vendor {
        0x1366 => Some(Kind::JLink),
        0x0483 if ST.contains(&u.product) => Some(Kind::StLink),
        _ if u.name.to_uppercase().contains("CMSIS-DAP") => Some(Kind::CmsisDap),
        // Arm DAPLink, and the Debug Probe of Raspberry Pi.
        0x0d28 if u.product == 0x0204 => Some(Kind::CmsisDap),
        0x2e8a if u.product == 0x000c => Some(Kind::CmsisDap),
        _ => None,
    }
}

fn linux(folder: &Path) -> Result<Vec<Usb>, String> {
    let mut out = vec![];
    for e in std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?.flatten() {
        let text = |f: &str| std::fs::read_to_string(e.path().join(f)).map(|t| t.trim().to_string()).unwrap_or_default();
        let number = |f: &str| u16::from_str_radix(&text(f), 16).ok();
        // The interfaces of a device stand beside it and have no numbers of their own.
        if let (Some(vendor), Some(product)) = (number("idVendor"), number("idProduct")) {
            out.push(Usb { vendor, product, name: text("product"), serial: text("serial") });
        }
    }
    Ok(out)
}

/// The answer of `ioreg -p IOUSB -l -w 0`: each device begins with `+-o`, its values stand as `"key" = value`.
fn mac(text: &str) -> Vec<Usb> {
    let mut out: Vec<Usb> = vec![];
    for line in text.lines() {
        if line.contains("+-o ") {
            out.push(Usb { vendor: 0, product: 0, name: String::new(), serial: String::new() });
            continue;
        }
        let Some((key, value)) = line.trim_start_matches([' ', '|']).split_once(" = ") else { continue };
        let Some(u) = out.last_mut() else { continue };
        let value = value.trim().trim_matches('"');
        match key.trim_matches('"') {
            "idVendor" => u.vendor = value.parse().unwrap_or(0),
            "idProduct" => u.product = value.parse().unwrap_or(0),
            "USB Product Name" => u.name = value.to_string(),
            "USB Serial Number" => u.serial = value.to_string(),
            _ => {}
        }
    }
    out.retain(|u| u.vendor != 0);
    out
}

/// Lines of `USB\VID_0483&PID_374B\0669FF...<tab>name`, as Windows names its devices.
fn windows(text: &str) -> Vec<Usb> {
    text.lines()
        .filter_map(|l| {
            let (id, name) = l.trim().split_once('\t').unwrap_or((l.trim(), ""));
            let mut parts = id.split('\\');
            let (_, numbers, serial) = (parts.next().filter(|p| *p == "USB")?, parts.next()?, parts.next()?);
            // A part of a device has &MI_ behind its numbers.
            let (v, p) = numbers.strip_prefix("VID_")?.split_once("&PID_")?;
            let number = |t: &str| u16::from_str_radix(t, 16).ok();
            // Without a serial number Windows makes one up, and it has & in it.
            Some(Usb { vendor: number(v)?, product: number(p)?, name: name.trim().to_string(), serial: if serial.contains('&') { String::new() } else { serial.to_string() } })
        })
        .collect()
}

fn devices() -> Result<Vec<Usb>, String> {
    let ask = |program: &str, args: &[&str]| -> Result<String, String> {
        let o = Command::new(program).args(args).stdin(Stdio::null()).output().map_err(|e| format!("{program}: {e}"))?;
        if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) } else { Err(format!("{program} did not list the USB devices")) }
    };
    if let Some(folder) = std::env::var_os("KERNEL_USB_DEVICES") {
        return linux(Path::new(&folder));
    }
    if cfg!(target_os = "macos") {
        Ok(mac(&ask("/usr/sbin/ioreg", &["-p", "IOUSB", "-l", "-w", "0"])?))
    } else if cfg!(windows) {
        Ok(windows(&ask("powershell.exe", &["-NoProfile", "-Command", "Get-PnpDevice -PresentOnly | Where-Object InstanceId -like 'USB\\VID_*' | ForEach-Object { $_.InstanceId + \"`t\" + $_.FriendlyName }"])?))
    } else {
        linux(Path::new(LINUX))
    }
}

fn plain(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

/// OpenOCD gives zeros for memory that it could not read, unless it is told to say so. It takes this only before it begins, and
/// the name of the command is not the same in all versions. One that knows neither starts all the same.
const HONEST: &str = "if {[catch {gdb report_data_abort enable}]} {catch {gdb_report_data_abort enable}}";

/// The server's program and its words.
fn server(with: &str, kind: Kind, serial: &str, target: &str, port: u16) -> Result<(&'static str, Vec<String>), String> {
    let port = port.to_string();
    let all = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    // Many copies of the ST-LINK have no serial number, or one that is no text. The only probe is found without it.
    if serial.is_empty() {
        let (program, mut words) = server(with, kind, "0", target, port.parse().unwrap_or(PORT))?;
        let named = words.iter().position(|w| matches!(w.as_str(), "-select" | "-u" | "adapter serial 0")).map(|i| if words[i] == "adapter serial 0" { i - 1 } else { i });
        if let Some(i) = named {
            words.drain(i..i + 2);
        }
        return Ok((program, words));
    }
    Ok(match with {
        "jlink" if kind == Kind::JLink => (if cfg!(windows) { "JLinkGDBServerCL" } else { "JLinkGDBServer" }, all(&["-select", &format!("USB={serial}"), "-device", target, "-if", "SWD", "-port", &port])),
        "jlink" => return Err(format!("the server of SEGGER does not work with a {}", kind.name())),
        "pyocd" => ("pyocd", all(&["gdbserver", "-u", serial, "-t", target, "-p", &port])),
        "openocd" => {
            ("openocd", all(&["-f", &format!("interface/{}.cfg", interface(kind)), "-c", &format!("adapter serial {serial}"), "-f", &format!("target/{target}.cfg"), "-c", HONEST, "-c", &format!("gdb_port {port}")]))
        }
        x => return Err(format!("--with {x}: openocd, pyocd or jlink")),
    })
}

/// The file of OpenOCD for a probe.
fn interface(kind: Kind) -> &'static str {
    match kind {
        Kind::JLink => "jlink",
        Kind::StLink => "stlink",
        Kind::CmsisDap => "cmsis-dap",
    }
}

/// The probes that are plugged in, by their serial numbers.
fn plugged() -> Result<Vec<(Kind, Usb)>, String> {
    let mut probes: Vec<(Kind, Usb)> = devices()?.into_iter().filter_map(|u| Some((kind(&u)?, u))).collect();
    probes.sort_by(|a, b| a.1.serial.cmp(&b.1.serial));
    Ok(probes)
}

/// The server for a probe when none is named.
fn usual(kind: Kind) -> &'static str {
    if kind == Kind::JLink { "jlink" } else { "openocd" }
}

/// Whether something listens there already.
fn busy(port: u16) -> bool {
    listens(&format!("127.0.0.1:{port}"))
}

/// Whether something listens at this address of this computer. A program that listens here is reached in much less than a second,
/// also when it is busy. Some firewalls and WSL give no answer at all for a closed port, and without a limit that took over two
/// minutes.
pub fn listens(server: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    server.to_socket_addrs().is_ok_and(|mut all| all.any(|a| TcpStream::connect_timeout(&a, std::time::Duration::from_secs(1)).is_ok()))
}

/// Where a server listens for GDB when nothing else is said.
const PORT: u16 = 3333;

/// The server of the one probe that is plugged in, ready to be started. Nothing was started yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    /// Its full path, from outside of the project.
    pub program: String,
    pub words: Vec<String>,
    /// It starts here and not in the project, whose files it would read otherwise.
    pub folder: PathBuf,
    /// Where it will listen.
    pub server: String,
}

/// The name of a chip was not given, and the project does not say it.
pub const NAME_IT: &str = "Write the chip as the server calls it, such as stm32f4x for OpenOCD or STM32F407VG for a J-Link. Only letters, digits, _, - and . can stand in it.";

/// The same choice as `kernel-cli probes --target TARGET --start`, for the window. More than one probe is not chosen between.
pub fn ready(target: &str) -> Result<Ready, String> {
    let target = target.trim();
    if !plain(target) {
        return Err(NAME_IT.into());
    }
    let (kind, serial) = the_one()?;
    let (program, words) = server(usual(kind), kind, &serial, target, PORT)?;
    let program = crate::tools::absolute(program)?;
    if busy(PORT) {
        return Err(format!("Something listens on port {PORT} already. If that is the server of your probe, give 127.0.0.1:{PORT} as the address."));
    }
    let folder = Path::new(&program).parent().ok_or("The folder of the server is not known.")?.to_path_buf();
    Ok(Ready { program, words, folder, server: format!("127.0.0.1:{PORT}") })
}

/// The same for a person who gave no name: the project's own files may say which chip it is for.
pub fn ready_in(target: &str, root: &Path) -> Result<Ready, String> {
    if !target.trim().is_empty() {
        return ready(target);
    }
    let kind = the_one()?.0;
    ready(&chip_of(root).and_then(|c| c.name(usual(kind) == "jlink")).ok_or(NAME_IT)?)
}

/// How a program is written into a chip over the one probe that is plugged in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loader {
    /// OpenOCD does all of it: write, read back, reset. Program, words, and the folder it starts in.
    Tool(String, Vec<String>, PathBuf),
    /// Kernel does it through the server of the probe.
    Server(Ready),
}

/// The loader for `elf`. An empty `target` is looked for in the project's files. Nothing was started yet.
pub fn loader(target: &str, root: &Path, elf: &Path) -> Result<Loader, String> {
    let (kind, serial) = the_one()?;
    if usual(kind) == "jlink" {
        return ready_in(target, root).map(Loader::Server);
    }
    let target = match target.trim() {
        "" => chip_of(root).and_then(|c| c.name(false)).ok_or(NAME_IT)?,
        t if plain(t) => t.to_string(),
        _ => return Err(NAME_IT.into()),
    };
    let program = crate::tools::absolute("openocd")?;
    let folder = Path::new(&program).parent().ok_or("The folder of the server is not known.")?.to_path_buf();
    Ok(Loader::Tool(program, writing(kind, &serial, &target, elf)?, folder))
}

/// Loading a program needs none of the ports of OpenOCD. Without this it fails when another program has one of them, such as the
/// server of a second board.
const NO_PORTS: &str = "foreach p {gdb_port tcl_port telnet_port} {catch {$p disabled}}";

/// The words with which OpenOCD writes a program, reads it back and starts it.
fn writing(kind: Kind, serial: &str, target: &str, elf: &Path) -> Result<Vec<String>, String> {
    // Between { and } OpenOCD takes a path as it stands, with its spaces and the \ of Windows.
    let path = elf.to_str().filter(|p| !p.contains(['{', '}', '\n'])).ok_or("The path of the program has signs that OpenOCD would read.")?;
    // On Windows a path that was resolved begins with \\?\, which OpenOCD does not know.
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut words = vec!["-f".to_string(), format!("interface/{}.cfg", interface(kind))];
    if !serial.is_empty() {
        words.extend(["-c".to_string(), format!("adapter serial {serial}")]);
    }
    words.extend(["-f".to_string(), format!("target/{target}.cfg"), "-c".to_string(), NO_PORTS.to_string(), "-c".to_string(), format!("program {{{path}}} verify reset exit")]);
    Ok(words)
}

/// The chip of a project as its own files name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The file of OpenOCD: stm32f4x.
    openocd: String,
    /// The whole name, where a file has it: STM32F407VG.
    whole: Option<String>,
}

impl Named {
    /// The name that the server knows. J-Link has to be told the whole one.
    pub fn name(&self, jlink: bool) -> Option<String> {
        if jlink { self.whole.clone() } else { Some(self.openocd.clone()) }
    }
}

/// The families of STM32 and the target file that OpenOCD has for each.
const STM32: [(&str, &str); 18] = [
    ("f0", "stm32f0x"), ("f1", "stm32f1x"), ("f2", "stm32f2x"), ("f3", "stm32f3x"), ("f4", "stm32f4x"), ("f7", "stm32f7x"), ("g0", "stm32g0x"), ("g4", "stm32g4x"), ("h5", "stm32h5x"),
    ("h7", "stm32h7x"), ("l0", "stm32l0"), ("l1", "stm32l1"), ("l4", "stm32l4x"), ("l5", "stm32l5x"), ("u5", "stm32u5x"), ("wb", "stm32wbx"), ("wl", "stm32wlx"), ("c0", "stm32c0x"),
];

/// Families whose names begin as one above and that need a file of their own. Which one is not said here, so the person is asked.
const OTHERS: [&str; 5] = ["wba", "wb0", "wl3", "h7r", "h7s"];

/// Which chip the files of a project are for: the `.ioc` of STM32CubeMX, the Makefile, the files of CMake, platformio.ini and
/// the names of the linker scripts. None when they name none, or chips of two families.
pub fn chip_of(root: &Path) -> Option<Named> {
    let mut texts: Vec<String> = vec![];
    for d in [root.to_path_buf(), root.join("cmake")] {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let (path, name) = (e.path(), e.file_name().to_string_lossy().to_lowercase());
            if name.ends_with(".ld") {
                texts.push(name);
            } else if (name.ends_with(".ioc") || name.ends_with(".cmake") || ["makefile", "gnumakefile", "cmakelists.txt", "cmakepresets.json", "platformio.ini"].contains(&name.as_str())) && e.metadata().is_ok_and(|m| m.is_file() && m.len() < 1 << 20) {
                texts.push(String::from_utf8_lossy(&std::fs::read(path).unwrap_or_default()).to_lowercase());
            }
        }
    }
    chip_in(&texts.join("\n"))
}

/// The same for a text in small letters.
fn chip_in(text: &str) -> Option<Named> {
    let mut found: Vec<&str> = vec![];
    for (sign, _) in ["stm32", "nucleo_", "disco_", "bluepill_", "blackpill_"].iter().flat_map(|s| text.match_indices(s).map(move |m| (m.0 + s.len(), m.1))) {
        if text.get(sign..sign + 3).is_some_and(|three| OTHERS.contains(&three)) {
            return None;
        }
        if let Some(f) = text.get(sign..sign + 2).and_then(|two| STM32.iter().find(|f| f.0 == two)) {
            found.push(f.1);
        }
    }
    for (word, file) in [("nrf52", "nrf52"), ("nrf51", "nrf51"), ("rp2040", "rp2040")] {
        if text.contains(word) {
            found.push(file);
        }
    }
    found.sort_unstable();
    found.dedup();
    let [one] = found[..] else { return None };
    // "mcu.username=stm32f407vgtx": the family, two digits, the letter of the pins and that of the flash.
    let whole = text.lines().find_map(|l| l.trim().strip_prefix("mcu.username=")).and_then(|n| n.get(..11)).filter(|n| n.starts_with("stm32") && n.bytes().all(|b| b.is_ascii_alphanumeric())).map(str::to_uppercase);
    let whole = whole.or_else(|| ["nrf52832_xxaa", "nrf52833_xxaa", "nrf52840_xxaa", "nrf51822_xxaa"].iter().find(|n| text.contains(**n)).map(|n| n.to_uppercase()));
    Some(Named { openocd: one.into(), whole })
}

/// The one probe that is plugged in, and its serial number. Empty: it has none that a server can be told.
fn the_one() -> Result<(Kind, String), String> {
    let probes = plugged()?;
    let (kind, usb) = match probes.as_slice() {
        [one] => (one.0, &one.1),
        [] => return Err("No debug probe was found on USB (J-Link, ST-LINK or CMSIS-DAP).".into()),
        all => return Err(format!("{} probes are plugged in, and which one is meant is not known. Leave only one, or start the server of one with kernel-cli probes --pick.", all.len())),
    };
    Ok((kind, if plain(&usb.serial) { usb.serial.clone() } else { String::new() }))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["pick", "target", "with", "port"], &["start"], USAGE)?;
    o.files(0, USAGE)?;
    let probes = plugged()?;
    let mut out = String::new();
    for (k, u) in &probes {
        out += &format!("{}\t{}\t{:04x}:{:04x} {}\n", if u.serial.is_empty() { "no serial number" } else { u.serial.as_str() }, k.name(), u.vendor, u.product, u.name);
    }
    if probes.is_empty() {
        return Ok(("No debug probe was found on USB (J-Link, ST-LINK or CMSIS-DAP).\n".into(), 5));
    }
    let hits: Vec<&(Kind, Usb)> = match o.one("pick")? {
        Some("") => return Err("--pick needs a serial number".into()),
        Some(p) => probes.iter().filter(|x| x.1.serial.to_uppercase().ends_with(&p.to_uppercase())).collect(),
        None => probes.iter().collect(),
    };
    let Some(target) = o.one("target")? else {
        if o.flag("start") {
            return Err(format!("--start needs --target\n\n{USAGE}"));
        }
        return Ok(match (o.one("pick")?, hits.as_slice()) {
            (None, _) => (out, 0),
            (Some(_), [(k, u)]) => (format!("{} {}\nThe line of its GDB server needs --target.\n", k.name(), u.serial), 0),
            (Some(p), []) => return Err(format!("no probe has the serial number {p}:\n{out}")),
            (Some(p), _) => (format!("Not checked: {} probes end with {p}:\n{out}", hits.len()), 5),
        });
    };
    let (kind, usb) = match hits.as_slice() {
        [one] => (one.0, &one.1),
        [] => return Err(format!("no probe has this serial number:\n{out}")),
        _ => return Ok((format!("Not checked: {} probes are there, and which one is meant is not known. Give --pick:\n{out}", hits.len()), 5)),
    };
    // With more than one probe the server is told the serial number, or it takes the first one that it finds.
    if usb.serial.is_empty() {
        return Ok((format!("Not checked: the probe has no serial number, so a server cannot be held to it. Plug in only this one and start its server by hand.\n{out}"), 5));
    }
    if !plain(&usb.serial) || !plain(target) {
        return Err("the serial number and the target may have only letters, digits, _, - and .".into());
    }
    let port: u16 = o.one("port")?.map_or(Ok(PORT), str::parse::<u16>).ok().filter(|p| *p >= 1024).ok_or("--port is 1024 to 65535")?;
    let with = o.one("with")?.unwrap_or(usual(kind));
    let (program, words) = server(with, kind, &usb.serial, target, port)?;
    let line = std::iter::once(program.to_string()).chain(words.iter().map(|w| if w.contains(' ') { format!("\"{w}\"") } else { w.clone() })).collect::<Vec<_>>().join(" ");
    let head = format!("{} {}, {}\n{line}\nThe other commands reach it with --server 127.0.0.1:{port}\n", kind.name(), usb.serial, usb.name);
    if !o.flag("start") {
        return Ok((head, 0));
    }
    if busy(port) {
        return Err(format!("something listens on port {port} already: end that server, or give another --port"));
    }
    let program = crate::tools::absolute(program)?;
    print!("{head}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    // OpenOCD looks for its files in the current folder first.
    let folder = Path::new(&program).parent().ok_or("the server's folder is not known")?;
    let status = Command::new(&program).args(&words).current_dir(folder).stdin(Stdio::null()).status().map_err(|e| format!("{program} could not start: {e}"))?;
    Ok(if status.success() { ("The server has ended.\n".into(), 0) } else { (format!("The server failed: it ended with {status}.\n"), 3) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_listens_is_found_and_a_closed_port_is_told_soon() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        assert!(listens(&at.to_string()) && busy(at.port()));
        // Port 1, below those that a system gives out. The port of `l` may be taken by a test beside this one once it is free.
        let begun = std::time::Instant::now();
        assert!(!listens("127.0.0.1:1") && !listens("no address"));
        assert!(begun.elapsed() < std::time::Duration::from_secs(20), "{:?}", begun.elapsed());
    }

    #[test]
    fn a_program_is_written_with_its_path_as_it_stands() {
        let words = writing(Kind::StLink, "0669", "stm32f4x", Path::new("/my work/build/fw.elf")).unwrap();
        assert_eq!(words, ["-f", "interface/stlink.cfg", "-c", "adapter serial 0669", "-f", "target/stm32f4x.cfg", "-c", NO_PORTS, "-c", "program {/my work/build/fw.elf} verify reset exit"]);
        assert_eq!(writing(Kind::CmsisDap, "", "rp2040", Path::new("a.elf")).unwrap(), ["-f", "interface/cmsis-dap.cfg", "-f", "target/rp2040.cfg", "-c", NO_PORTS, "-c", "program {a.elf} verify reset exit"]);
        assert_eq!(writing(Kind::StLink, "", "stm32f4x", Path::new(r"\\?\C:\my work\fw.elf")).unwrap().last().unwrap(), r"program {C:\my work\fw.elf} verify reset exit");
        assert!(writing(Kind::StLink, "", "stm32f4x", Path::new("/a} shutdown {/fw.elf")).is_err());
    }

    #[test]
    fn the_files_of_a_project_name_its_chip() {
        let chip = |t: &str| chip_in(&t.to_lowercase()).map(|c| (c.openocd, c.whole));
        assert_eq!(chip("Mcu.Family=STM32F4\nMcu.UserName=STM32F407VGTx\nMcu.Name=STM32F407V(E-G)Tx"), Some(("stm32f4x".into(), Some("STM32F407VG".into()))));
        assert_eq!(chip("C_DEFS = -DUSE_HAL_DRIVER -DSTM32L053xx\nstm32l053r8tx_flash.ld"), Some(("stm32l0".into(), None)));
        assert_eq!(chip("[env:a]\nboard = nucleo_g431rb"), Some(("stm32g4x".into(), None)));
        assert_eq!(chip("target_compile_definitions(fw PRIVATE NRF52840_XXAA)"), Some(("nrf52".into(), Some("NRF52840_XXAA".into()))));
        // A WBA and an H7S are not what the files for a WB and an H7 are for.
        assert_eq!((chip("-DSTM32WBA52xx"), chip("board = nucleo_h7s3l8"), chip("-DSTM32WB55xx")), (None, None, Some(("stm32wbx".into(), None))));
        // Two chips, and none.
        assert_eq!(chip("-DSTM32F407xx\n-DSTM32L053xx"), None);
        assert_eq!(chip("project(tool C)"), None);
    }

    #[test]
    fn devices_are_read_from_what_a_mac_and_windows_say() {
        let text = "+-o Root  <class IORegistryEntry>\n  +-o STM32 STLink@14100000  <class IOUSBHostDevice>\n  |   {\n  |     \"idProduct\" = 14155\n  |     \"USB Product Name\" = \"STM32 STLink\"\n  |     \"idVendor\" = 1155\n  |     \"USB Serial Number\" = \"0669FF35\"\n  |   }\n";
        let want = Usb { vendor: 0x0483, product: 0x374b, name: "STM32 STLink".into(), serial: "0669FF35".into() };
        assert_eq!(mac(text), std::slice::from_ref(&want));
        assert_eq!(kind(&want), Some(Kind::StLink));
        let text = "USB\\VID_1366&PID_0101\\000683012345\tJ-Link driver\r\nUSB\\VID_1366&PID_0105&MI_00\\7&1&0\tJLink CDC\r\nUSB\\VID_0D28&PID_0204\\6&2a&0&1\tDAPLink\r\n";
        let all = windows(text);
        assert_eq!(all.iter().map(|u| (kind(u), u.serial.as_str())).collect::<Vec<_>>(), [(Some(Kind::JLink), "000683012345"), (Some(Kind::CmsisDap), "")]);
        // A copy of a probe without a serial number is not named to its server.
        assert_eq!(server("openocd", Kind::StLink, "", "stm32f1x", 3333).unwrap().1, ["-f", "interface/stlink.cfg", "-f", "target/stm32f1x.cfg", "-c", HONEST, "-c", "gdb_port 3333"]);
        assert_eq!(server("pyocd", Kind::CmsisDap, "", "nrf52840", 3333).unwrap().1, ["gdbserver", "-t", "nrf52840", "-p", "3333"]);
        // A serial port of ST is no probe.
        assert_eq!(kind(&Usb { vendor: 0x0483, product: 0x5740, name: "STM32 Virtual ComPort".into(), serial: "1".into() }), None);
    }
}

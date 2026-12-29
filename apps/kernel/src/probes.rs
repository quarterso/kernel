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
    Ok(match with {
        "jlink" if kind == Kind::JLink => (if cfg!(windows) { "JLinkGDBServerCL" } else { "JLinkGDBServer" }, all(&["-select", &format!("USB={serial}"), "-device", target, "-if", "SWD", "-port", &port])),
        "jlink" => return Err(format!("the server of SEGGER does not work with a {}", kind.name())),
        "pyocd" => ("pyocd", all(&["gdbserver", "-u", serial, "-t", target, "-p", &port])),
        "openocd" => {
            let interface = match kind {
                Kind::JLink => "jlink",
                Kind::StLink => "stlink",
                Kind::CmsisDap => "cmsis-dap",
            };
            ("openocd", all(&["-f", &format!("interface/{interface}.cfg"), "-c", &format!("adapter serial {serial}"), "-f", &format!("target/{target}.cfg"), "-c", HONEST, "-c", &format!("gdb_port {port}")]))
        }
        x => return Err(format!("--with {x}: openocd, pyocd or jlink")),
    })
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

/// The same choice as `kernel-cli probes --target TARGET --start`, for the window. More than one probe is not chosen between.
pub fn ready(target: &str) -> Result<Ready, String> {
    let target = target.trim();
    if !plain(target) {
        return Err("Write the chip as the server calls it, such as stm32f4x for OpenOCD or STM32F407VG for a J-Link. Only letters, digits, _, - and . can stand in it.".into());
    }
    let probes = plugged()?;
    let (kind, usb) = match probes.as_slice() {
        [one] => (one.0, &one.1),
        [] => return Err("No debug probe was found on USB (J-Link, ST-LINK or CMSIS-DAP).".into()),
        all => return Err(format!("{} probes are plugged in, and which one is meant is not known. Leave only one, or start the server of one with kernel-cli probes --pick.", all.len())),
    };
    if usb.serial.is_empty() || !plain(&usb.serial) {
        return Err("The probe has no serial number that a server can be held to. Start its server by hand, and give its address.".into());
    }
    let (program, words) = server(usual(kind), kind, &usb.serial, target, PORT)?;
    let program = crate::tools::absolute(program)?;
    if busy(PORT) {
        return Err(format!("Something listens on port {PORT} already. If that is the server of your probe, give 127.0.0.1:{PORT} as the address."));
    }
    let folder = Path::new(&program).parent().ok_or("The folder of the server is not known.")?.to_path_buf();
    Ok(Ready { program, words, folder, server: format!("127.0.0.1:{PORT}") })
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
    fn devices_are_read_from_what_a_mac_and_windows_say() {
        let text = "+-o Root  <class IORegistryEntry>\n  +-o STM32 STLink@14100000  <class IOUSBHostDevice>\n  |   {\n  |     \"idProduct\" = 14155\n  |     \"USB Product Name\" = \"STM32 STLink\"\n  |     \"idVendor\" = 1155\n  |     \"USB Serial Number\" = \"0669FF35\"\n  |   }\n";
        let want = Usb { vendor: 0x0483, product: 0x374b, name: "STM32 STLink".into(), serial: "0669FF35".into() };
        assert_eq!(mac(text), std::slice::from_ref(&want));
        assert_eq!(kind(&want), Some(Kind::StLink));
        let text = "USB\\VID_1366&PID_0101\\000683012345\tJ-Link driver\r\nUSB\\VID_1366&PID_0105&MI_00\\7&1&0\tJLink CDC\r\nUSB\\VID_0D28&PID_0204\\6&2a&0&1\tDAPLink\r\n";
        let all = windows(text);
        assert_eq!(all.iter().map(|u| (kind(u), u.serial.as_str())).collect::<Vec<_>>(), [(Some(Kind::JLink), "000683012345"), (Some(Kind::CmsisDap), "")]);
        // A serial port of ST is no probe.
        assert_eq!(kind(&Usb { vendor: 0x0483, product: 0x5740, name: "STM32 Virtual ComPort".into(), serial: "1".into() }), None);
    }
}

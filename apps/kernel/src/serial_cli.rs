//! The serial line from the command line: `ports` lists them and says the speed the project talks at, `serial` reads a
//! port with times, saves the log and sends lines, `plot` draws the numbers of a saved log. `ports --pick` keeps the port and
//! the speed of a project, and `upload` builds, flashes and then reads that port, in one go.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use quarter_compat::ProjectSetup;
use quarter_serial::Record;

use crate::field;

pub const PORTS_USAGE: &str = "kernel-cli ports [--repo FOLDER] [--pick PORT [--baud N] | --forget]\n\n  --pick    keep this port, and the speed, for the project: serial and upload take them from then on\n  --forget  take the choice away\n\nExit 0 listed or kept, 5 no port found or the kept one is not there, 2 bad input.";
pub const SERIAL_USAGE: &str = "kernel-cli serial [--port PORT] [--baud N] [--repo FOLDER] [--seconds 10] [--out LOG] [--send TEXT ...] [--eol lf|crlf|none] [--send-after 0] [--expect TEXT] [--plot FILE.svg]\n\nWithout --port the one kept with ports --pick is taken, else the only USB port; without --baud the kept speed, else the one the project says. --out and --plot are never overwritten.\nExit 0 done, 3 --expect was not seen, 5 nothing came, 2 bad input.";
pub const PLOT_USAGE: &str = "kernel-cli plot LOG --svg FILE.svg [--channel NAME ...]\n\nLOG is a log saved by kernel-cli serial (with times) or plain lines (then the line number stands for the time).\nExit 0 drawn, 5 lines with numbers were left out, 2 bad input or no number.";

pub fn ports_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(ports(args))
}
pub fn serial_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(serial(args))
}
pub fn upload_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(upload(args))
}
pub fn plot_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(plot(args))
}

/// (speed, where it was read). None: nothing says it.
fn project_speed(repo: &str) -> Option<(u32, String)> {
    let root = Path::new(repo);
    let setup = ProjectSetup::load(root);
    let (speed, from) = crate::upload::speed(crate::upload::tool(&setup.tasks)?, root);
    Some((speed, from?))
}

fn found() -> Vec<(String, bool, String)> {
    let mut v: Vec<_> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| match p.port_type {
            serialport::SerialPortType::UsbPort(u) => (p.port_name, true, u.product.or(u.manufacturer).unwrap_or_else(|| format!("USB {:04x}:{:04x}", u.vid, u.pid))),
            _ => (p.port_name, false, "not USB".to_string()),
        })
        .collect();
    v.sort();
    v
}

/// The port and the speed that a person chose for a project. The file stands in Kernel's settings folder, by the folder.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Choice {
    port: String,
    baud: Option<u32>,
}

fn choices_file() -> Result<PathBuf, String> {
    Ok(crate::run_task::window_settings().ok_or("Kernel's settings folder cannot be found")?.join("serial-ports.json"))
}

fn choices() -> Result<BTreeMap<String, Choice>, String> {
    let at = choices_file()?;
    match std::fs::read_to_string(&at) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{} cannot be read: {e}", at.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{}: {e}", at.display())),
    }
}

fn chosen(repo: &str) -> Result<Option<Choice>, String> {
    let Some(key) = crate::trust::key(Path::new(repo)) else { return Err(format!("{repo} is not a folder")) };
    Ok(choices()?.remove(&key))
}

/// Keeps a choice for a project, or takes it away. The file is made beside itself and put in place whole.
fn keep(repo: &str, choice: Option<Choice>) -> Result<(), String> {
    let key = crate::trust::key(Path::new(repo)).ok_or_else(|| format!("{repo} is not a folder"))?;
    let mut all = choices()?;
    match choice {
        Some(c) => all.insert(key, c),
        None => all.remove(&key),
    };
    let at = choices_file()?;
    let part = at.with_extension(format!("{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(at.parent().unwrap_or(Path::new("."))).and_then(|()| std::fs::write(&part, text)).and_then(|()| std::fs::rename(&part, &at)).map_err(|e| format!("{}: {e}", at.display()))
}

/// Whether a port is on this computer now. A name that a rule of the system gives it (/dev/serial/by-id/...) and a pseudo
/// terminal are not in the list.
fn there(port: &str, all: &[(String, bool, String)]) -> bool {
    all.iter().any(|p| p.0 == port) || (cfg!(unix) && port.starts_with('/') && Path::new(port).exists())
}

fn speed(text: &str) -> Result<u32, String> {
    text.parse::<u32>().ok().filter(|b| (50..=12_000_000).contains(b)).ok_or_else(|| format!("--baud {text} is not a speed"))
}

/// The port for a command: the one that is named, the one that was kept, or the only USB port.
fn port_for(named: Option<&str>, kept: Option<&Choice>) -> Result<String, String> {
    if let Some(p) = named {
        return Ok(p.to_string());
    }
    let all = found();
    if let Some(c) = kept {
        return if there(&c.port, &all) { Ok(c.port.clone()) } else { Err(format!("{} was chosen for this project and is not there now: plug the board in, or choose with kernel-cli ports --pick", c.port)) };
    }
    let usb: Vec<String> = all.into_iter().filter(|p| p.1).map(|p| p.0).collect();
    crate::upload::pick(None, &usb).ok_or_else(|| format!("{} USB ports were found: give --port, or choose one with kernel-cli ports --pick", usb.len()))
}

fn ports(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "pick", "baud"], &["forget"], PORTS_USAGE)?;
    o.files(0, PORTS_USAGE)?;
    let all = found();
    let repo = o.one("repo")?.unwrap_or(".");
    if o.flag("forget") {
        keep(repo, None)?;
        return Ok(("No port is kept for this project any more.\n".into(), 0));
    }
    if let Some(port) = o.one("pick")? {
        if !there(port, &all) {
            return Err(format!("{port} is not on this computer"));
        }
        let baud = o.one("baud")?.map(speed).transpose()?;
        keep(repo, Some(Choice { port: port.into(), baud }))?;
        let said = baud.map(|b| (b, "your choice".to_string())).or_else(|| project_speed(repo));
        return Ok((format!("Kept for this project: {port}, {}\n", said.map_or_else(|| "and no speed: nothing in its files says it, give --baud".into(), |(b, from)| format!("{b} baud (from {from})"))), 0));
    }
    if o.one("baud")?.is_some() {
        return Err(format!("--baud goes with --pick\n\n{PORTS_USAGE}"));
    }
    let kept = chosen(repo)?;
    let mut t = String::new();
    for (name, usb, what) in &all {
        t += &format!("{name}\t{}{what}\n", if *usb { "USB: " } else { "" });
    }
    if all.is_empty() {
        t = "No serial port was found.\n".into();
    }
    t += &match project_speed(repo) {
        Some((s, from)) => format!("Speed of this project: {s} (from {from})\n"),
        None => "Speed of this project: nothing in its files says it; give --baud\n".into(),
    };
    let mut code = if all.is_empty() { 5 } else { 0 };
    if let Some(c) = kept {
        let here = there(&c.port, &all);
        code = if here { 0 } else { 5 };
        t += &format!("Chosen for this project: {}{}{}\n", c.port, c.baud.map(|b| format!(" at {b} baud")).unwrap_or_default(), if here { "" } else { ", which is not there now" });
    }
    Ok((t, code))
}

fn new_file(path: &str) -> Result<std::fs::File, String> {
    std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(|e| format!("{path}: {e} (a file is never overwritten)"))
}

fn serial(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["port", "baud", "repo", "seconds", "out", "send", "eol", "send-after", "expect", "plot"], &[], SERIAL_USAGE)?;
    if !o.pos.is_empty() {
        return Err(SERIAL_USAGE.into());
    }
    let seconds = |name: &str, or: f64| -> Result<f64, String> { o.one(name)?.map_or(Ok(or), |v| v.parse().ok().filter(|n: &f64| n.is_finite() && *n >= 0.0 && *n <= 604_800.0).ok_or_else(|| format!("--{name} is a number of seconds"))) };
    let (long, after) = (seconds("seconds", 10.0)?, seconds("send-after", 0.0)?);
    let eol = match o.one("eol")?.unwrap_or("lf") {
        "lf" => "\n",
        "crlf" => "\r\n",
        "none" => "",
        x => return Err(format!("--eol {x}: lf, crlf or none")),
    };
    let repo = o.one("repo")?.unwrap_or(".");
    // With both named nothing has to be looked up.
    let kept = if o.one("port")?.is_some() && o.one("baud")?.is_some() { None } else { chosen(repo)? };
    let (baud, from) = match (o.one("baud")?, kept.as_ref().and_then(|c| c.baud)) {
        (Some(b), _) => (speed(b)?, "--baud".to_string()),
        (None, Some(b)) => (b, "your choice".to_string()),
        (None, None) => project_speed(repo).ok_or("nothing in the project says the speed: give --baud")?,
    };
    let port = port_for(o.one("port")?, kept.as_ref())?;
    let out = o.one("out")?;
    if let Some(p) = out.filter(|p| Path::new(p).symlink_metadata().is_ok()) {
        return Err(format!("{p} is there already: it is not overwritten"));
    }
    let svg = o.one("plot")?;
    if let Some(p) = svg.filter(|p| Path::new(p).symlink_metadata().is_ok()) {
        return Err(format!("{p} is there already: it is not overwritten"));
    }
    let part = svg.map(|p| format!("{p}.part"));
    if let Some(p) = part.as_deref().filter(|p| Path::new(p).symlink_metadata().is_ok()) {
        return Err(format!("{p} is there already: it is not overwritten"));
    }
    let mut drawn = Instant::now();
    let mut line = serialport::new(&port, baud).timeout(Duration::from_millis(20)).open().map_err(|e| format!("{port} cannot be opened: {e}"))?;
    // Made only when the port is open: a port that is not there leaves no empty log behind.
    let mut log = out.map(new_file).transpose()?;
    let started = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now());
    let head = format!("# {port} at {baud} baud (from {from}), from {}\n", started.format("%Y-%m-%dT%H:%M:%SZ"));
    let mut record = Record::default();
    record.listening_began();
    let mut to_send = o.many("send");
    let expect = o.one("expect")?;
    let start = Instant::now();
    let (mut written, mut seen) = (0u64, expect.is_none());
    let mut buf = [0u8; 4096];
    let mut lost = None;
    let mut full = head.clone();
    if let Some(f) = &mut log {
        f.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    }
    while start.elapsed().as_secs_f64() < long {
        if !to_send.is_empty() && start.elapsed().as_secs_f64() >= after {
            for text in to_send.drain(..) {
                line.write_all(format!("{text}{eol}").as_bytes()).and_then(|()| line.flush()).map_err(|e| format!("\"{text}\" could not be sent: {e}"))?;
                record.sent(start.elapsed().as_secs_f64(), text);
            }
        }
        match line.read(&mut buf) {
            Ok(0) => {}
            Ok(n) => record.take(start.elapsed().as_secs_f64(), &buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => {
                lost = Some(e.to_string());
                break;
            }
        }
        let fresh = (record.gone + record.lines.len() as u64).saturating_sub(written).min(record.lines.len() as u64) as usize;
        for l in record.lines.iter().skip(record.lines.len() - fresh) {
            let text = format!("{:.3}  {}{}\n", l.t, if l.ours { "> " } else { "" }, l.text);
            if !l.ours && expect.is_some_and(|x| l.text.contains(x)) {
                seen = true;
            }
            if let Some(f) = &mut log {
                f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
            }
            full += &text;
        }
        written = record.gone + record.lines.len() as u64;
        // The picture follows the port: made anew beside itself about once a second, then put in place whole.
        if let (Some(p), Some(part)) = (svg, part.as_deref()) {
            if drawn.elapsed() >= Duration::from_secs(1) {
                drawn = Instant::now();
                if let Ok((picture, _)) = draw(&record, &[]) {
                    new_file(part)?.write_all(picture.as_bytes()).map_err(|e| e.to_string())?;
                    std::fs::rename(part, p).map_err(|e| format!("{p}: {e}"))?;
                }
            }
        }
        if expect.is_some() && seen {
            break;
        }
    }
    let open = record.open();
    if !open.is_empty() {
        // In the log it gets no line end, since it had none: "2" may be the half of "24", and who reads the log has to know.
        let text = format!("{:.3}  {open}", start.elapsed().as_secs_f64());
        seen |= expect.is_some_and(|x| open.contains(x));
        if let Some(f) = &mut log {
            f.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
        }
        full += &text;
        full.push('\n');
    }
    let mut t = full;
    let mut code = 0;
    if let Some(p) = svg {
        match draw(&record, &[]) {
            Ok((picture, said)) => {
                let part = part.as_deref().unwrap_or_default();
                new_file(part)?.write_all(picture.as_bytes()).map_err(|e| e.to_string())?;
                std::fs::rename(part, p).map_err(|e| format!("{p}: {e}"))?;
                t += &format!("{said}Plot: {p}\n");
            }
            Err(e) => {
                t += &format!("Not checked: {e}\n");
                code = 5;
            }
        }
    }
    if record.bytes == 0 {
        t += "Not checked: nothing came from the port.\n";
        code = 5;
    }
    if let Some(x) = expect.filter(|_| !seen) {
        t += &format!("FAIL: \"{x}\" was not seen\n");
        code = 3;
    }
    if let Some(e) = lost {
        t += &format!("Not checked: the port was lost: {e}\n");
        if code == 0 {
            code = 5;
        }
    }
    Ok((t, code))
}

pub const UPLOAD_USAGE: &str = "kernel-cli upload [--repo FOLDER] [--port PORT] [--baud N] [--seconds 10] [--expect TEXT] [--out LOG] [--yes]\n\nBuilds the project and flashes it with its own tool (PlatformIO, ESP-IDF, west, Arduino, cargo embed, Pico SDK), then reads the serial port.\nWithout --yes the lines are only shown. It runs only in a folder trusted in the window.\n\nExit 0 the tool said that the board has it and the port was read, 3 the build or the upload failed or --expect was not seen, 5 not checked, 2 bad input.";

/// Build, flash and watch: what the window's button does.
fn upload(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo", "port", "baud", "seconds", "expect", "out"], &["yes"], UPLOAD_USAGE)?;
    o.files(0, UPLOAD_USAGE)?;
    let repo = o.one("repo")?.unwrap_or(".");
    let root = std::path::absolute(repo).and_then(crate::place::real).map_err(|e| format!("{repo}: {e}"))?;
    let tasks = ProjectSetup::load(&root).tasks;
    let plan = crate::upload::plan(&tasks, &root).ok_or("this project has no upload that Kernel knows (PlatformIO, ESP-IDF, west, Arduino, cargo embed, Pico SDK)")?;
    let kept = chosen(repo)?;
    let port = port_for(o.one("port")?, kept.as_ref())?;
    let (baud, from) = match (o.one("baud")?, kept.as_ref().and_then(|c| c.baud)) {
        (Some(b), _) => (speed(b)?, "--baud".to_string()),
        (None, Some(b)) => (b, "your choice".to_string()),
        (None, None) => (plan.speed, plan.speed_from.clone().unwrap_or_else(|| "a guess: nothing in the project says it".into())),
    };
    if let Some(p) = o.one("out")?.filter(|p| Path::new(p).symlink_metadata().is_ok()) {
        return Err(format!("{p} is there already: it is not overwritten"));
    }
    let head = format!("{}: {}\nThen {port} at {baud} baud (from {from})\n", plan.tool.name(), crate::upload::command(&plan, Some(&port))?);
    if !o.flag("yes") {
        return Ok((format!("{head}Not checked: nothing was run. Add --yes to build, flash and watch.\n"), 5));
    }
    crate::run_task::trusted(&root)?;
    let boards: Vec<String> = found().into_iter().map(|p| p.0).chain(there(&port, &[]).then(|| port.clone())).collect();
    // The person's own shell started this command: its tools are on the path already.
    let done = crate::upload::run(&plan, Some(&port), &boards, &crate::upload::Shell::plain(), &[], Duration::from_secs(900), &AtomicBool::new(false), |l| eprintln!("{l}"));
    let mut t = format!("{head}{}. {}\n", done.outcome.title(), done.outcome.detail());
    if !done.outcome.watch() {
        return Ok((format!("{t}FAIL: nothing new is known to be on the board, so the port was not read\n"), 3));
    }
    let mut words: Vec<String> = ["--port", &port, "--baud", &baud.to_string()].map(String::from).to_vec();
    for name in ["seconds", "expect", "out"] {
        if let Some(v) = o.one(name)? {
            words.extend([format!("--{name}"), v.to_string()]);
        }
    }
    let (read, code) = serial(&words)?;
    t += &read;
    if done.outcome.good() {
        return Ok((t, code));
    }
    t += "Not checked: the tool did not say that the board took the firmware, so this can be the program from before\n";
    Ok((t, if code == 0 { 5 } else { code }))
}

const COLOURS: [&str; 8] = ["#1f77b4", "#d62728", "#2ca02c", "#ff7f0e", "#9467bd", "#8c564b", "#e377c2", "#17becf"];

/// The picture and a line for each curve. Each curve has its own vertical scale, written in its name.
fn draw(r: &Record, only: &[&str]) -> Result<(String, String), String> {
    for name in only {
        if !r.channels.iter().any(|c| c.name == *name) {
            return Err(format!("no number called \"{name}\" is in the log (there are: {})", r.channels.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")));
        }
    }
    let shown: Vec<_> = r.channels.iter().filter(|c| (only.is_empty() || only.contains(&c.name.as_str())) && c.v.iter().any(|v| v.is_finite())).collect();
    if shown.is_empty() {
        return Err("no number to draw".into());
    }
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let t0 = shown.iter().filter_map(|c| c.t.front()).copied().fold(f64::INFINITY, f64::min);
    let t1 = shown.iter().filter_map(|c| c.t.back()).copied().fold(f64::NEG_INFINITY, f64::max);
    let span = if t1 > t0 { t1 - t0 } else { 1.0 };
    let (w, h, gap) = (900.0, 160.0, 30.0);
    let mut s = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" font-family=\"sans-serif\" font-size=\"12\">\n<rect width=\"100%\" height=\"100%\" fill=\"white\"/>\n", w + 20.0, (h + gap) * shown.len() as f64 + 20.0);
    let mut said = String::new();
    for (i, c) in shown.iter().enumerate() {
        let values = || c.v.iter().copied().filter(|v| v.is_finite());
        let (min, max) = (values().fold(f64::INFINITY, f64::min), values().fold(f64::NEG_INFINITY, f64::max));
        let mean = values().sum::<f64>() / values().count() as f64;
        let line = format!("{}: {} points, min {min}, max {max}, mean {mean:.4}", c.name, values().count());
        said += &format!("{line}\n");
        let top = 10.0 + i as f64 * (h + gap);
        let range = if max > min { max - min } else { 1.0 };
        let points: String = c.t.iter().zip(&c.v).filter(|(_, v)| v.is_finite()).map(|(t, v)| format!("{:.2},{:.2} ", 10.0 + (t - t0) / span * w, top + gap - 8.0 + h - if max > min { (v - min) / range * h } else { h / 2.0 })).collect();
        s += &format!("<text x=\"10\" y=\"{:.0}\">{} (time {t0:.3} to {t1:.3})</text>\n<polyline fill=\"none\" stroke=\"{}\" points=\"{}\"/>\n", top + 14.0, esc(&line), COLOURS[i % COLOURS.len()], points.trim_end());
    }
    s += "</svg>\n";
    Ok((s, said))
}

fn plot(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["svg", "channel"], &[], PLOT_USAGE)?;
    let path = &o.files(1, PLOT_USAGE)?[0];
    let out = o.need("svg", PLOT_USAGE)?;
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let timed = text.starts_with("# ") && text.contains(" baud ");
    let mut r = Record::default();
    let mut unread = 0;
    for (i, line) in text.split_inclusive('\n').enumerate() {
        let Some(line) = line.strip_suffix('\n') else {
            unread += 1; // a last line without an end may be half a number
            continue;
        };
        if !timed {
            r.take((i + 1) as f64, format!("{line}\n").as_bytes());
        } else if !line.starts_with('#') {
            match line.split_once("  ").and_then(|(t, rest)| Some((t.parse::<f64>().ok()?, rest))) {
                Some((_, rest)) if rest.starts_with("> ") => {}
                Some((t, rest)) => r.take(t, format!("{rest}\n").as_bytes()),
                None => unread += 1,
            }
        }
    }
    let (picture, mut said) = draw(&r, &o.many("channel"))?;
    new_file(out)?.write_all(picture.as_bytes()).map_err(|e| e.to_string())?;
    if !timed {
        said += "The log holds no times: the line number stands for the time.\n";
    }
    let left = r.skipped + unread;
    if left > 0 {
        said += &format!("Not checked: {left} line(s) were cut or damaged and gave no point\n");
    }
    if r.restarts > 0 {
        said += &format!("Not checked: the board's clock went back {} time(s): only the last run of such a curve is drawn\n", r.restarts);
    }
    said += &format!("Plot: {out}\n");
    Ok((said, if left > 0 || r.restarts > 0 { 5 } else { 0 }))
}

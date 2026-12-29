//! `kernel-cli in-service watch` (row 146): devices in service, watched for as long as it runs.
//!
//! The readings come as files that your server puts into the `--inbox` folder, and with `--listen` straight from the devices:
//! one connection, one line for each reading, `device,time,name,value,unit`, answered with `ok` or with why it was refused.
//! What is taken stands in `received-DATE.csv` of the inbox before it is answered. There is no login and no encryption on that
//! port: open it only on a network of your own.
//!
//! Each round holds all readings against the specification by the clock of this computer. A value outside a limit is a fault
//! for as long as it is younger than `--silent-after`. A fault that was not there in the round before is an alert: it is
//! printed, written into ALERTS.csv (`time,state,what,found`), and given to `--on-alert PROGRAM` as three words: `new` or
//! `cleared`, what, and what was found. Each alert is told once, also over a restart, since the open ones are read back out of
//! ALERTS.csv. When the program fails, the alert is not written down, and is tried again in the next round.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use quarter_report::Answer;

use crate::field;
use crate::in_service::{self, Reading};

pub const USAGE: &str = "kernel-cli in-service watch SPEC.csv --inbox FOLDER --devices DEVICES.csv --silent-after 24h --alerts ALERTS.csv [--listen ADDRESS:PORT] [--on-alert PROGRAM] [--every 60s] [--rounds N]\n\n  --inbox     the folder that your server writes telemetry into (*.csv: device,time,name,value,unit)\n  --listen    take readings from the devices too, one line each; anybody who reaches this port can send\n  --alerts    each new fault and each one that is over, once\n  --on-alert  a program that gets three words: new or cleared, what, and what was found\n  --rounds    end after so many rounds; without it, it goes on until it is stopped\n\nExit, after the last round: 0 every device was heard and is inside the specification, 3 one is not, 5 something is not checked, 2 bad input.";

/// The longest line that a device may send, and the most connections at a time.
const LINE: u64 = 300;
const GUESTS: usize = 64;

fn clock() -> DateTime<Utc> {
    std::time::SystemTime::now().into()
}

/// A line of a device as a row, or why it is refused. What would change the meaning of the file is not taken.
fn row(line: &str) -> Result<String, String> {
    let line = line.trim();
    if line.starts_with('#') || line.chars().any(|c| c == '"' || c.is_control()) {
        return Err("a line has no quotes and no control signs, and does not begin with #".into());
    }
    let cells: Vec<String> = line.split(',').map(|c| c.trim().to_string()).collect();
    let cells: [String; 5] = cells.try_into().map_err(|_| "write device,time,name,value,unit".to_string())?;
    if cells[0].is_empty() || cells[2].is_empty() {
        return Err("a reading has a device and a name".into());
    }
    let whole = cells.join(",");
    in_service::reading(cells)?;
    Ok(whole)
}

/// Writes one row behind the others of its day.
fn keep(inbox: &Path, row: &str) -> Result<(), String> {
    let at = inbox.join(format!("received-{}.csv", clock().format("%Y-%m-%d")));
    let new = !at.exists();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&at).map_err(|e| e.to_string())?;
    let text = format!("{}{row}\n", if new { "device,time,name,value,unit\n" } else { "" });
    f.write_all(text.as_bytes()).map_err(|e| e.to_string())
}

fn serve(s: TcpStream, inbox: &Path, door: &Mutex<()>) -> std::io::Result<()> {
    s.set_read_timeout(Some(Duration::from_secs(60)))?;
    let mut answers = s.try_clone()?;
    let mut lines = BufReader::new(s);
    loop {
        let mut line: Vec<u8> = vec![];
        lines.by_ref().take(LINE).read_until(b'\n', &mut line)?;
        // The end, or a line that was cut: half a value must not pass for a whole one.
        if line.last() != Some(&b'\n') {
            return Ok(());
        }
        let done = std::str::from_utf8(&line).map_err(|_| "it is not text".to_string()).and_then(row).and_then(|r| {
            let _shut = door.lock().unwrap_or_else(PoisonError::into_inner);
            keep(inbox, &r)
        });
        match done {
            Ok(()) => answers.write_all(b"ok\n")?,
            Err(e) => answers.write_all(format!("refused: {e}\n").as_bytes())?,
        }
    }
}

fn listen(at: &str, inbox: &Path, door: &Arc<Mutex<()>>) -> Result<(), String> {
    let l = TcpListener::bind(at).map_err(|e| format!("{at}: {e}"))?;
    say(&format!("Listening on {}", l.local_addr().map_err(|e| e.to_string())?));
    let (inbox, door, guests) = (inbox.to_path_buf(), Arc::clone(door), Arc::new(AtomicUsize::new(0)));
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            if guests.load(Ordering::SeqCst) >= GUESTS {
                continue;
            }
            guests.fetch_add(1, Ordering::SeqCst);
            let (inbox, door, guests) = (inbox.clone(), Arc::clone(&door), Arc::clone(&guests));
            std::thread::spawn(move || {
                let _ = serve(s, &inbox, &door);
                guests.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    Ok(())
}

fn say(t: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{t}").and_then(|()| out.flush());
}

/// The alerts that are still open in the file, with what was found.
fn open_ones(file: &Path) -> Result<BTreeMap<String, String>, String> {
    let mut open = BTreeMap::new();
    if !file.exists() {
        return Ok(open);
    }
    let bad = |e: String| format!("{}: {e}", file.display());
    let mut r = csv::Reader::from_path(file).map_err(|e| bad(e.to_string()))?;
    for rec in r.records() {
        let rec = rec.map_err(|e| bad(e.to_string()))?;
        match (rec.get(1), rec.get(2), rec.get(3)) {
            (Some("new"), Some(what), Some(found)) => {
                open.insert(what.to_string(), found.to_string());
            }
            (Some("cleared"), Some(what), _) => {
                open.remove(what);
            }
            _ => return Err(bad("this is no file of alerts (time,state,what,found)".into())),
        }
    }
    Ok(open)
}

fn write_alert(file: &Path, state: &str, what: &str, found: &str) -> Result<(), String> {
    let new = !file.exists();
    let f = std::fs::OpenOptions::new().create(true).append(true).open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut w = csv::Writer::from_writer(f);
    let now = clock().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    if new {
        w.write_record(["time", "state", "what", "found"]).map_err(|e| e.to_string())?;
    }
    w.write_record([now.as_str(), state, what, found]).map_err(|e| e.to_string())?;
    w.flush().map_err(|e| format!("{}: {e}", file.display()))
}

/// Gives an alert to the person's own program. False: it did not take it.
fn tell(program: Option<&str>, state: &str, what: &str, found: &str) -> bool {
    let Some(p) = program else { return true };
    match Command::new(p).args([state, what, found]).stdin(Stdio::null()).stdout(Stdio::null()).status() {
        Ok(s) if s.success() => true,
        Ok(s) => {
            say(&format!("Not told: {p} ended with {s}. {what} is tried again in the next round"));
            false
        }
        Err(e) => {
            say(&format!("Not told: {p}: {e}. {what} is tried again in the next round"));
            false
        }
    }
}

/// The readings of the inbox, and the files that could not be read.
fn collect(inbox: &Path) -> Result<(Vec<Reading>, Vec<(String, String)>), String> {
    let mut files: Vec<PathBuf> = vec![];
    for e in std::fs::read_dir(inbox).map_err(|e| format!("{}: {e}", inbox.display()))? {
        files.push(e.map_err(|e| format!("{}: {e}", inbox.display()))?.path());
    }
    files.retain(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("csv")));
    files.sort();
    let (mut all, mut lost) = (vec![], vec![]);
    for f in files {
        match in_service::readings(&f.to_string_lossy()) {
            Ok(r) => all.extend(r),
            Err(e) => lost.push((format!("File {}", f.file_name().unwrap_or_default().to_string_lossy()), e)),
        }
    }
    Ok((all, lost))
}

pub(crate) fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["inbox", "devices", "silent-after", "alerts", "listen", "on-alert", "every", "rounds"], &[], USAGE)?;
    let limits = in_service::limits(&o.files(1, USAGE)?[0])?;
    let devices = in_service::devices(o.need("devices", USAGE)?)?;
    let silent = o.need("silent-after", USAGE)?;
    let most = in_service::span(silent).ok_or("--silent-after is a whole number with s, min, h or d, such as 24h")?;
    let every = in_service::span(o.one("every")?.unwrap_or("60s")).ok_or("--every is a whole number with s, min, h or d, such as 60s")?;
    let rounds = o.one("rounds")?.map(|n| n.parse::<u64>().ok().filter(|n| *n > 0).ok_or("--rounds is a whole number above 0")).transpose()?;
    let inbox = Path::new(o.need("inbox", USAGE)?);
    if !inbox.is_dir() {
        return Err(format!("{} is not a folder", inbox.display()));
    }
    let alerts = Path::new(o.need("alerts", USAGE)?);
    let folder = alerts.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if crate::place::real(folder).map_err(|e| format!("{}: {e}", folder.display()))? == crate::place::real(inbox).map_err(|e| format!("{}: {e}", inbox.display()))? {
        return Err("the alerts do not go into the inbox: they would be read as telemetry".into());
    }
    let program = o.one("on-alert")?;
    let mut open = open_ones(alerts)?;
    let door = Arc::new(Mutex::new(()));
    if let Some(at) = o.one("listen")? {
        listen(at, inbox, &door)?;
    }
    let mut done = 0u64;
    loop {
        let (all, lost) = {
            let _shut = door.lock().unwrap_or_else(PoisonError::into_inner);
            collect(inbox)?
        };
        let mut out = in_service::judge(&limits, &devices, &all, clock(), (silent, most), Some(most));
        out.lines.extend(lost.into_iter().map(|(file, why)| field::Line::open(&file, why)));
        let mut now: BTreeMap<String, String> = BTreeMap::new();
        for l in out.lines.iter().filter(|l| l.v.answer != Answer::Held) {
            // A value that was only missing and is now outside its limit is an alert of its own.
            let what = if l.v.answer == Answer::Crossed { l.v.what.clone() } else { format!("{} (not checked)", l.v.what) };
            now.entry(what).or_insert_with(|| if l.v.found.is_empty() { l.note.clone() } else { l.v.found.clone() });
        }
        for (what, found) in &now {
            if !open.contains_key(what) && tell(program, "new", what, found) {
                write_alert(alerts, "new", what, found)?;
                say(&format!("New: {what}: {found}"));
                open.insert(what.clone(), found.clone());
            }
        }
        let over: Vec<String> = open.keys().filter(|w| !now.contains_key(*w)).cloned().collect();
        for what in over {
            if tell(program, "cleared", &what, &open[&what]) {
                write_alert(alerts, "cleared", &what, &open[&what])?;
                say(&format!("Cleared: {what}"));
                open.remove(&what);
            }
        }
        done += 1;
        if rounds.is_some_and(|n| done >= n) {
            return Ok(field::finish(&out, false));
        }
        std::thread::sleep(Duration::from_secs(every.unsigned_abs()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_a_device_is_a_whole_row_or_refused() {
        assert_eq!(row(" a1, 2026-03-01T12:00:00Z,battery,3.3,V\r\n").unwrap(), "a1,2026-03-01T12:00:00Z,battery,3.3,V");
        for bad in ["#a1,2026-03-01T12:00:00Z,battery,3.3,V", "a1,2026-03-01T12:00:00Z,battery,3.3", "a1,2026-03-01T12:00:00,battery,3.3,V", "a1,2026-03-01T12:00:00Z,battery,low,V", "\"a1,2026-03-01T12:00:00Z,battery,3.3,V", ",2026-03-01T12:00:00Z,battery,3.3,V", ""] {
            assert!(row(bad).is_err(), "{bad}");
        }
    }
}

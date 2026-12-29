//! Row 146, devices in service against their specification, through the program, on made-up telemetry. By hand: at noon on
//! 2 March, a device last heard at noon on 1 March was heard 24 hours ago, which is still in time; one second earlier is not.
//! The watch is tried as it runs: the test plays two devices that send over TCP, and a pager. No real device sent anything.

#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SPEC: &str = "name,least,most,unit\nbattery,3.3,4.2,V\ntemperature,,60,degC\n";
const GOOD: &str = "device,time,name,value,unit\na1,2026-03-01T12:00:00Z,battery,3.3,V\na1,2026-03-01T12:00:00Z,temperature,60,degC\nb2,2026-03-02T12:30:00+01:00,battery,4.2,V\nb2,2026-03-02T11:00:00Z,temperature,-5,degC\n";

#[test]
fn row_146_a_device_outside_its_limits_or_silent_is_found() {
    let p = Project::new("service146", &[("spec.csv", SPEC), ("d.csv", "device\na1\nb2\n"), ("t.csv", GOOD)]);
    let ask = |more: &[&str]| p.cli(&[&["in-service", "spec.csv", "t.csv"][..], more, &["--devices", "d.csv", "--now", "2026-03-02T12:00:00Z", "--silent-after", "24h"]].concat());
    // Each value stands exactly at its limit.
    let (code, out) = ask(&[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("2 heard in time and inside every limit") && out.contains("values: 4"), "{out}");
    assert!(ask(&["t.csv"]).1.contains("values: 4"), "a row that comes twice counts once");
    let with = |text: &str, code: i32, holds: &[&str]| {
        p.put("t.csv", text);
        let (c, out) = ask(&[]);
        assert_eq!(c, code, "{out}");
        holds.iter().for_each(|h| assert!(out.contains(h), "{h}: {out}"));
    };
    // One battery goes low twice and comes back: the first time and the count are told.
    with(&format!("{GOOD}a1,2026-03-01T11:00:00Z,battery,3.1,V\na1,2026-03-01T10:00:00Z,battery,3.2,V\n"), 3, &["a1 battery: 3.2 V at 2026-03-01T10:00:00Z, 2 of 3 values outside, 3.3 the last", "1 heard in time"]);
    with(&GOOD.replace("2026-03-01T12:00:00Z", "2026-03-01T11:59:59Z"), 3, &["a1 heard: last at 2026-03-01T11:59:59Z"]);
    with(&GOOD.lines().filter(|l| !l.starts_with("b2")).map(|l| format!("{l}\n")).collect::<String>(), 3, &["b2 heard: never"]);
    // The battery is still heard, and the temperature stopped more than 24 hours ago.
    with(&GOOD.replace("a1,2026-03-01T12:00:00Z,temperature", "a1,2026-02-01T12:00:00Z,temperature"), 5, &["a1 temperature", "Last sent at 2026-02-01T12:00:00Z"]);
    // The battery was not sent for more than 24 hours and came back inside its limits.
    with(&format!("{GOOD}a1,2026-02-20T12:00:00Z,battery,3.9,V\n"), 5, &["a1 battery", "Nothing was sent from 2026-02-20T12:00:00Z to 2026-03-01T12:00:00Z", "1 heard in time"]);
    // Another unit, a value that never came, a device that nobody listed, and a clock that runs ahead.
    with(&GOOD.replace("3.3,V", "3300,mV"), 5, &["nothing is converted"]);
    with(&GOOD.replace("b2,2026-03-02T11:00:00Z,temperature,-5,degC\n", ""), 5, &["b2 temperature: ", "no such value"].map(|h| h.trim_end_matches(": ")));
    with(&format!("{GOOD}c3,2026-03-02T11:00:00Z,battery,4,V\n"), 5, &["Device c3"]);
    with(&GOOD.replace("a1,2026-03-01T12:00:00Z", "a1,2027-03-01T12:00:00Z"), 3, &["a1 heard: never", "from after --now"]);
    with(&GOOD.replace("12:00:00Z,battery", "12:00:00,battery"), 2, &["is not a time with its zone"]);
}

/// The watch as a program of its own, stopped when the test ends.
struct Watch(Child, String);

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn watch(p: &Project) -> Watch {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kernel-cli"))
        .args(["in-service", "watch", "spec.csv", "--inbox", "inbox", "--devices", "d.csv", "--silent-after", "6s", "--every", "1s", "--alerts", "alerts.csv", "--listen", "127.0.0.1:0", "--on-alert", "./pager"])
        .current_dir(&p.root)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    let at = first.strip_prefix("Listening on ").unwrap_or_else(|| panic!("{first}")).to_string();
    // The rest is read, so that the program never waits for a full pipe.
    std::thread::spawn(move || lines.map_while(Result::ok).for_each(|l| println!("watch: {l}")));
    Watch(c, at)
}

/// A device: sends one line as the device would, and gives the answer.
fn send(at: &str, line: &str) -> String {
    let mut s = TcpStream::connect(at).unwrap();
    s.write_all(format!("{line}\n").as_bytes()).unwrap();
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).unwrap();
    answer.trim().to_string()
}

#[cfg(unix)]
#[test]
fn row_146_devices_are_watched_and_each_new_fault_is_told_once() {
    let p = Project::new("watch146", &[("spec.csv", "name,least,most,unit\nbattery,3.3,4.2,V\n"), ("d.csv", "device\na1\nb2\n"), ("inbox/readme.txt", "no telemetry\n"), ("pager", "#!/bin/sh\necho \"$1 $2\" >> pages.txt\n")]);
    run("chmod", &["755", "pager"], &p.root);
    let now = || run("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"], &p.root).trim().to_string();
    let text = |f: &str| std::fs::read_to_string(p.root.join(f)).unwrap_or_default();
    let count = |f: &str, w: &str| text(f).lines().filter(|l| l.contains(w)).count();
    let pages = |w: &str| text("pages.txt").lines().filter(|l| *l == w).count();
    // Both devices send every 300 ms, a1 the first value and b2 the second, until the alert is there.
    let until = |at: &str, a1: Option<&str>, b2: Option<&str>, page: &str| {
        let end = Instant::now() + Duration::from_secs(40);
        while pages(page) == 0 {
            assert!(Instant::now() < end, "no \"{page}\": {}", text("alerts.csv"));
            for (device, v) in [("a1", a1), ("b2", b2)] {
                if let Some(v) = v {
                    assert_eq!(send(at, &format!("{device},{},battery,{v},V", now())), "ok");
                }
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    };
    let w = watch(&p);
    // Nobody has sent anything yet: that is told, and it is over when they do.
    until(&w.1, None, None, "new b2 heard");
    until(&w.1, Some("3.9"), Some("4.0"), "cleared b2 heard");
    assert!(send(&w.1, "a1,yesterday,battery,3.9,V").starts_with("refused"));
    // a1 goes low, and stays low for some rounds: one alert.
    until(&w.1, Some("3.1"), Some("4.0"), "new a1 battery");
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        send(&w.1, &format!("a1,{},battery,3.1,V", now()));
        send(&w.1, &format!("b2,{},battery,4.0,V", now()));
        std::thread::sleep(Duration::from_millis(300));
    }
    assert_eq!(pages("new a1 battery"), 1, "{}", text("pages.txt"));
    assert!(count("alerts.csv", "new,a1 battery,") == 1 && text("alerts.csv").contains("3.1 V at "), "{}", text("alerts.csv"));
    // Started again, it knows what it has told. The battery is good again, and 6 seconds later that is told.
    drop(w);
    let w = watch(&p);
    until(&w.1, Some("3.9"), Some("4.0"), "cleared a1 battery");
    assert_eq!(pages("new a1 battery"), 1, "{}", text("pages.txt"));
    // b2 falls silent, while a1 goes on.
    std::fs::remove_file(p.root.join("pages.txt")).unwrap();
    until(&w.1, Some("3.9"), None, "new b2 heard");
    assert_eq!(count("pages.txt", "a1"), 0, "{}", text("pages.txt"));
    drop(w);
    // A file of the server that is cut is said. The pager does not work: the alert is not written down as told.
    p.put("inbox/export.csv", "device,time,name,value,unit\na1,2026-03-01T12:00:00Z,batt");
    let once = |pager: &str| p.cli(&["in-service", "watch", "spec.csv", "--inbox", "inbox", "--devices", "d.csv", "--silent-after", "6s", "--alerts", "alerts.csv", "--rounds", "1", "--on-alert", pager]);
    let (code, out) = once("./no-pager");
    assert!(code == 3 && out.contains("Not told: ./no-pager") && count("alerts.csv", "new,File export.csv (not checked),") == 0, "{out}");
    let (_, out) = once("./pager");
    assert!(out.contains("New: File export.csv") && count("alerts.csv", "new,File export.csv (not checked),") == 1, "{out}");
}

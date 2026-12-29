//! `swo` as a program. The bytes are written by hand after the ARMv7-M packet format: 01 XX is one byte on stimulus port 0,
//! 02 is two, 03 is four; 0x11 is port 2, one byte; 17 pc is a PC sample (hardware source 2, 4 bytes); 15 00 is asleep;
//! 0E nn mm is an exception trace (number nn, function 1 entered); C0 .. a local timestamp with a continuation; 70 overflow.

use std::io::Write;
use std::process::Command;

fn run(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(args).output().unwrap();
    (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

fn file(tag: &str, bytes: &[u8]) -> String {
    let p = std::env::temp_dir().join(format!("kernel-cli-swo-{}-{tag}", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    p.to_string_lossy().into_owned()
}

// sync, "Hi" on port 0 as two one-byte packets, "!\n" as one two-byte packet, 'Z' on port 2, a timestamp, two samples of
// 0x08000120 and one asleep, exception 22 entered.
const GOOD: &[u8] = &[0, 0, 0, 0, 0, 0x80, 0x01, b'H', 0x01, b'i', 0x02, b'!', b'\n', 0x11, b'Z', 0xC0, 0x83, 0x02, 0x17, 0x20, 0x01, 0x00, 0x08, 0x17, 0x20, 0x01, 0x00, 0x08, 0x15, 0x00, 0x0E, 22, 0x10];

#[test]
fn a_capture_is_decoded() {
    let f = file("good", GOOD);
    let (code, out) = run(&["swo", &f]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Port 0: \"Hi!\\n\"") && out.contains("Port 2: \"Z\""), "{out}");
    assert!(out.contains("0x08000120 x2, asleep x1"), "{out}");
    assert!(out.contains("Exceptions: entered 22"), "{out}");
    assert_eq!(run(&["swo", &f, "--port", "0"]), (Some(0), "Hi!\n".to_string()));
    // Overflow, and a packet cut at the end: Not checked.
    let mut lost = GOOD.to_vec();
    lost.extend([0x70, 0x03, b'a']);
    let (code, out) = run(&["swo", &file("lost", &lost)]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("1 overflow packet") && out.contains("is cut: 1 of 4 bytes"), "{out}");
    assert_eq!(run(&["swo", &file("empty", b"")]).0, Some(5));
    assert_eq!(run(&["swo", "/no/such"]).0, Some(2));
}

#[test]
fn rtt_is_read_from_a_probe_server_over_tcp() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap().to_string();
    let t = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        s.write_all(b"boot\ntemp 21\n").unwrap();
    });
    let save = file("saved", b"");
    // `--out` writes a new file only, so the one made above to name it is taken away.
    std::fs::remove_file(&save).unwrap();
    let (code, out) = run(&["swo", "--tcp", &at, "--format", "rtt", "--out", &save]);
    t.join().unwrap();
    assert_eq!((code, out.as_str()), (Some(0), "boot\ntemp 21\n"));
    assert_eq!(std::fs::read(&save).unwrap(), b"boot\ntemp 21\n");
    // Nothing listens: an error, not an empty pass.
    assert_eq!(run(&["swo", "--tcp", "127.0.0.1:1", "--format", "rtt"]).0, Some(2));
}

#[test]
fn an_earlier_capture_is_never_written_over() {
    let (input, kept) = (file("new", GOOD), file("kept", b"yesterday"));
    let (code, out) = run(&["swo", &input, "--out", &kept]);
    assert_eq!(code, Some(2), "{out}");
    assert!(out.contains("never written over"), "{out}");
    assert_eq!(std::fs::read(&kept).unwrap(), b"yesterday");
    // Nothing that came leaves no file behind.
    let none = format!("{kept}.none");
    assert_eq!(run(&["swo", &file("nothing", b""), "--out", &none]).0, Some(5));
    assert!(!std::path::Path::new(&none).exists());
}

/// 103 exceptions and 21 places: the lists end at 100 and 20, and say so.
#[test]
fn a_list_that_is_cut_says_how_much_is_left_out() {
    let mut bytes: Vec<u8> = [0x0Eu8, 22, 0x10].repeat(103);
    bytes.extend((0..21u8).flat_map(|i| [0x17, 2 * i, 0x01, 0x00, 0x08]));
    let (code, out) = run(&["swo", &file("many", &bytes)]);
    assert_eq!(code, Some(0), "{out}");
    let line = |v: &str| out.lines().find(|l| l.contains(v)).unwrap_or_else(|| panic!("{v}: {out}")).to_string();
    assert!(line("Exceptions:").ends_with("entered 22, and 3 more"), "{out}");
    assert!(line("PC samples").ends_with(", and 1 more"), "{out}");
}

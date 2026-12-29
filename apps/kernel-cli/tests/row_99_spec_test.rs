//! Row 99, test hardware against its specification by recording data, through the program. The hardware is a stand-in on a
//! pseudo terminal that prints its supply and its temperature, as in the tests of the serial monitor; no board was tried.
//! By hand: the temperatures are 20 to 24 and the supply is 3.3 throughout. The first line may have begun before anybody
//! listened, so the 20 does not count: 4 temperatures from 21 to 24, and 5 supplies.

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

const UNIT: &str = "import os,pty,time,tty\nm,s=pty.openpty()\ntty.setraw(s)\nprint(os.ttyname(s),flush=True)\nos.read(m,100)\nfor i in range(5):\n    os.write(m,b'temp: %d\\nsupply: 3.3\\n'%(20+i)); time.sleep(0.05)\ntime.sleep(6)\n";
const SPEC: &str = "name,least,most,unit,points\ntemp,10,24,degC,4\nsupply,3.2,3.4,V,5\n";

#[test]
fn row_99_a_unit_is_recorded_and_held_against_its_specification() {
    if cfg!(windows) {
        println!("skipped: no pseudo terminal on Windows, so no unit stands here");
        return;
    }
    let p = Project::new("spec99", &[("spec.csv", SPEC)]);
    let mut board = Command::new("python3").args(["-c", UNIT]).stdout(Stdio::piped()).spawn().unwrap();
    let mut port = String::new();
    BufReader::new(board.stdout.take().unwrap()).read_line(&mut port).unwrap();
    let (code, out) = p.cli(&["spec-test", "spec.csv", "--unit", "SN-0042", "--port", port.trim(), "--baud", "9600", "--seconds", "3", "--send", "measure", "--log", "sn42.log", "--out", "sn42.md"]);
    let _ = board.kill();
    let _ = board.wait();
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("4 values from 21 to 24 degC") && out.contains("5 values from 3.3 to 3.3 V"), "{out}");
    let doc = p.read("sn42.md");
    assert!(doc.contains("# Test of SN-0042 against spec.csv") && doc.contains("| temp | 10 | 24 | degC |") && doc.contains("SHA-256") && doc.contains("9600 baud"), "{doc}");
    assert!(p.read("sn42.log").contains("  supply: 3.3"));

    // A unit that goes away in the middle of a line: what it had said is not a whole test.
    let gone = UNIT.replace("time.sleep(6)", "os.write(m,b'temp: 2'); time.sleep(0.5)");
    let mut board = Command::new("python3").args(["-c", &gone]).stdout(Stdio::piped()).spawn().unwrap();
    let mut port = String::new();
    BufReader::new(board.stdout.take().unwrap()).read_line(&mut port).unwrap();
    let (code, out) = p.cli(&["spec-test", "spec.csv", "--unit", "SN-0043", "--port", port.trim(), "--baud", "9600", "--seconds", "3", "--send", "measure", "--log", "sn43.log"]);
    let _ = board.wait();
    assert!(code == 5 && out.contains("The port was lost") && out.contains("4 values from 21 to 24 degC") && out.contains("were cut or damaged"), "{out}");
    assert!(p.read("sn43.log").ends_with("  temp: 2"), "a line that had no end gets none");

    // The record is judged again, against a tighter limit, more points and a value that the unit does not give.
    let ask = |spec: String| {
        p.put("other.csv", &spec);
        p.cli(&["spec-test", "other.csv", "--unit", "SN-0042", "--from", "sn42.log"])
    };
    let (code, out) = ask(SPEC.replace("10,24", "10,23"));
    assert!(code == 3 && out.contains("24 degC at") && out.contains("1 of 4"), "{out}");
    let (code, out) = ask(SPEC.replace("V,5", "V,500"));
    assert!(code == 5 && out.contains("asks for 500"), "{out}");
    let (code, out) = ask(format!("{SPEC}current,,1,A,1\n"));
    assert!(code == 5 && out.contains("No value of this name came"), "{out}");
    assert_eq!(ask(SPEC.replace("10,24", "24,10")).0, 2);
    // A log worked out by hand: nothing is damaged here, and every value counts.
    p.put("hand.log", "# /dev/x at 9600 baud (from --baud), from 2026-03-01T12:00:00Z\n0.100  > measure\n0.150  p: 99\n0.200  temp: 24\n0.300  temp: 10\n");
    p.put("t.csv", "name,least,most,unit,points\ntemp,10,24,degC,2\n");
    let hand = |more: &[&str]| p.cli(&[&["spec-test", "t.csv", "--unit", "x", "--from", "hand.log"][..], more].concat());
    let (code, out) = hand(&[]);
    assert!(code == 0 && out.contains("2 values from 10 to 24 degC"), "{out}");
    p.put("hand.log", "# /dev/x at 9600 baud (from --baud), from 2026-03-01T12:00:00Z\n0.150  p: 99\n0.200  temp: 24\n0.300  temp: 10\n0.400  temp: 1");
    assert_eq!(hand(&[]).0, 5, "a cut last line may be half a number");
    // A value every 0.1 s, and none from 1.1 s to 6 s: the unit was not seen for most of the test.
    let every = |from: usize| (from..from + 11).map(|n| format!("{}.{}00  temp: 20\n", n / 10, n % 10)).collect::<String>();
    p.put("hand.log", &format!("# /dev/x at 9600 baud (from --baud), from 2026-03-01T12:00:00Z\n0.050  p: 1\n{}{}", every(1), every(60)));
    let (code, out) = hand(&[]);
    assert!(code == 5 && out.contains("There is no sample from 1.10") && !out.contains("PASS        temp"), "{out}");
    p.put("hand.log", &format!("# /dev/x at 9600 baud (from --baud), from 2026-03-01T12:00:00Z\n0.050  p: 1\n{}", every(1)));
    let (code, out) = hand(&[]);
    assert_eq!(code, 0, "{out}");
    // More values than are kept, and the one outside is among the first.
    let many = "0.200  temp: 24\n".repeat(500_001);
    p.put("hand.log", &format!("# /dev/x at 9600 baud (from --baud), from 2026-03-01T12:00:00Z\n0.100  p: 1\n0.150  temp: 99\n{many}"));
    let (code, out) = hand(&[]);
    assert!(code == 5 && out.contains("the first ones are not read"), "{out}");
}

//! What Kernel does when it quits while a chip is debugged. It is alone in its file: it ends all sessions of its process.

#[path = "jobs_c/chip.rs"]
mod chip;
#[path = "jobs_c/common.rs"]
mod common;

use std::sync::mpsc::channel;
use std::time::Duration;

use kernel::chip_debug::{ChipEvent, Order, Request, Session, heard, let_all_go};

#[test]
fn all_chips_are_let_go_when_kernel_quits_and_one_that_was_not_is_said() {
    let p = common::Project::new("ses-quit", &[]);
    let Some(c) = chip::build(&p.root) else { return };
    let begin = |c: chip::Chip| {
        let (server, chip) = c.serve();
        let (send, events) = channel();
        let s = Session::start(Request { elf: p.root.join("a.elf"), root: p.root.clone(), server, patience: Duration::ZERO, points: vec![], watches: vec![] }, move |e| _ = send.send(e));
        s.order(Order::Go);
        while !matches!(events.recv_timeout(Duration::from_secs(20)).expect("it runs"), ChipEvent::Runs) {}
        (s, chip)
    };
    let (_good, first) = begin(c.clone());
    let (_bad, second) = begin(chip::Chip { keeps: true, ..c.clone() });
    let words = let_all_go();
    assert!(words.len() == 1 && words[0].contains("stands still"), "{words:?}");
    assert!(first.join().unwrap().left && !second.join().unwrap().left);
    assert!(let_all_go().is_empty(), "it is said once");

    // One that ended before, while Kernel stayed open: it is said at the end when no window heard it, and only then.
    let ended = || {
        let (server, chip) = chip::Chip { keeps: true, ..c.clone() }.serve();
        let (send, events) = channel();
        let s = Session::start(Request { elf: p.root.join("a.elf"), root: p.root.clone(), server, patience: Duration::ZERO, points: vec![], watches: vec![] }, move |e| _ = send.send(e));
        while !matches!(events.recv_timeout(Duration::from_secs(20)).expect("it stands"), ChipEvent::Stands(..)) {}
        s.leave();
        let words = loop {
            if let ChipEvent::Ended { words, good } = events.recv_timeout(Duration::from_secs(20)).expect("the end") {
                assert!(!good);
                break words;
            }
        };
        chip.join().unwrap();
        words
    };
    let words = ended();
    assert_eq!(let_all_go(), [words]);
    let words = ended();
    assert!(heard(&words) && !heard(&words), "{words}");
    assert!(let_all_go().is_empty(), "a person has heard it");
}

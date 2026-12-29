//! `kernel-cli flash-wear` as a program, made-up plans with hand sums worked a second way.
//! Ring: record 48 B + header 4 B = 52, rounded up to the write size 8 B = 56 B. Sector 4096 B less a 16 B header = 4080 B holds
//! 4080 / 56 = 72 records (72 x 56 = 4032). 2000 writes a day / 72 = 27.78 erases a day over 8 sectors of 100000 erases:
//! 8 x 100000 x 72 / 2000 = 28800 days = 78.8501 years. Amplification 4096 / (72 x 48) = 1.18519. The ring keeps one sector
//! erased ahead of the writer: moving into it erases the oldest sector, so right after a move only (8 - 2) x 72 = 432 records are held for sure (at most (8 - 1) x 72 = 504).
//! In place: 48 B records, 85 in a sector (85 x 48 = 4080), 2 sectors = 170 places. 100 writes a day to the busiest sector,
//! endurance 10000: 10000 / 100 = 100 days = 0.27379 years. Amplification 4096 / 48 = 85.3333.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

const RING: &str = "# made up\nlayout ring\nrecord size 48 B\nrecord header 4 B\nwrite size 8 B\nsector header 16 B\nwrites per day 2000\nsector size 4 KiB\nsectors 8\nerase endurance 100000\nkeep records 432\nrequired life 28800 days\nend\n";
const INPLACE: &str = "layout in-place\nrecord size 48 B\nwrite size 4 B\nwrites per day 100\nsector size 4 KiB\nsectors 2\nerase endurance 10000\nrecords 100\nrequired life 100 days\nend\n";

fn fw(tag: &str, text: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let p = std::env::temp_dir().join(format!("kernel-cli-flash-{}-{}-{tag}.txt", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("flash-wear").arg(&p).args(args).output().unwrap();
    let _ = std::fs::remove_file(&p);
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_ring_hand_sums_hold_at_the_edge_and_fail_just_past_it() {
    let (code, out, err) = fw("a", RING, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("a record takes: 56 B (48 B + header 4 B, rounded up to 8 B)") && out.contains("records in a sector: 72") && out.contains("ring always holds: 432 records, at most 504"), "{out}");
    assert!(out.contains("write amplification: 1.18519") && out.contains("erases a day: 27.7778 in all, 3.47222 for each sector"), "{out}");
    assert!(out.contains("PASS        Years to wear-out: 78.8501 years (28800 days). 0 years to spare of 78.8501 years"), "{out}");
    assert!(out.contains("PASS        Records fit: 432 records in 432. 0 to spare") && out.contains("All 4 checks PASS."), "{out}");
    let (code, out, _) = fw("b", &RING.replace("28800 days", "28801 days"), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Years to wear-out") && out.contains("short of"), "{out}");
    let (code, out, _) = fw("c", &RING.replace("keep records 432", "keep records 433"), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Records fit: 433 records in 432. 1 too many"), "{out}");
    // Years are read as 365.25 days: 78.8501026694 years is 28800 days and not a day less.
    let (code, out, _) = fw("y", &RING.replace("28800 days", "78.850102 years"), &[]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out, _) = fw("y2", &RING.replace("28800 days", "78.850103 years"), &[]);
    assert_eq!(code, Some(3), "{out}");
}

/// A ring written record by record: the writer fills a sector, moves into the sector that is already erased, and erases the oldest
/// one so that one is always erased ahead. The fewest records ever held after the first full round is the number to rely on.
fn simulate(sectors: usize, per: usize) -> usize {
    let mut held = vec![0usize; sectors];
    let (mut at, mut moves, mut min) = (0usize, 0usize, usize::MAX);
    for _ in 0..sectors * per * 6 {
        held[at] += 1;
        if held[at] == per {
            // Move into the sector that is erased, and erase the oldest so that one is erased ahead again.
            at = (at + 1) % sectors;
            held[(at + 1) % sectors] = 0;
            moves += 1;
            if moves > sectors {
                min = min.min(held.iter().sum());
            }
        }
    }
    min
}

#[test]
fn the_ring_is_judged_by_what_it_holds_after_a_move_not_at_its_fullest() {
    // 4 records of 64 B in a 256 B sector, 5 sectors: sure for (5 - 2) x 4 = 12 records, at most (5 - 1) x 4 = 16.
    assert_eq!(simulate(5, 4), 12);
    assert_eq!(simulate(8, 72), 432);
    assert_eq!(simulate(3, 4), 4);
    let plan = |sectors: u32, keep: u32| format!("layout ring\nrecord size 64 B\nwrites per day 100\nsector size 256 B\nsectors {sectors}\nerase endurance 100000\nkeep records {keep}\nrequired life 1 days\nend\n");
    let (code, out, _) = fw("sim", &plan(5, 12), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("ring always holds: 12 records, at most 16") && out.contains("Records fit: 12 records in 12"), "{out}");
    let (code, out, _) = fw("sim2", &plan(5, 13), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Records fit: 13 records in 12. 1 too many"), "{out}");
    // Two sectors guarantee nothing: any keep above 0 fails; and the simulation agrees.
    assert_eq!(simulate(2, 4), 0);
    let (code, out, _) = fw("two", &plan(2, 1), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Records fit: 1 records in 0") && out.contains("ring always holds: 0 records, at most 4"), "{out}");
}

#[test]
fn the_in_place_layout_wears_the_busiest_sector() {
    let (code, out, err) = fw("a", INPLACE, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("places for records: 170 records") && out.contains("write amplification: 85.3333") && out.contains("erases a day: 100 in the busiest sector"), "{out}");
    assert!(out.contains("PASS        Years to wear-out: 0.27379 years (100 days)") || out.contains("Years to wear-out: 0.273785 years (100 days)"), "{out}");
    // More sectors do not help the busiest one; a day more asked fails.
    let (code, out, _) = fw("b", &INPLACE.replace("sectors 2", "sectors 20").replace("100 days", "101 days"), &[]);
    assert_eq!(code, Some(3), "{out}");
    let (code, out, _) = fw("c", &INPLACE.replace("records 100", "records 171"), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("Records fit: 171 records in 170. 1 too many"), "{out}");
}

#[test]
fn what_cannot_be_judged_is_not_checked_and_a_record_too_big_fails() {
    let (code, out, _) = fw("nokeep", &RING.replace("keep records 432\n", ""), &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("Not checked") && out.contains("The ring always holds 432"), "{out}");
    let (code, out, _) = fw("big", &RING.replace("record size 48 B", "record size 5000 B"), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Record fits a sector") && out.contains("Not checked") && !out.contains("PASS        Years"), "{out}");
    let (code, out, _) = fw("one", &RING.replace("sectors 8", "sectors 1"), &[]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL        Sectors of a ring") && out.contains("needs 2 sectors"), "{out}");
    // What is taken when the file does not say is printed.
    let (code, out, _) = fw("taken", &RING.replace("record header 4 B\n", "").replace("write size 8 B\n", "").replace("sector header 16 B\n", ""), &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Taken as they are: record header 0 B (not in the file), write size 1 B (not in the file), sector header 0 B (not in the file)."), "{out}");
}

#[test]
fn bad_input_is_refused_with_its_line() {
    let mut cases: Vec<(String, &str)> = vec![
        (String::new(), "is empty"),
        (RING.replace("end\n", ""), "not `end`"),
        (format!("{RING}sectors 4\n"), "follows the line end"),
        (RING.replace("sectors 8", "colour red"), "does not start with a known word"),
        (RING.replace("sectors 8", "sectors 8\nsectors 9"), "line 10: sectors is there twice (line 9)"),
        (RING.replace("record size 48 B", "record size 48"), "line 3: record size: \"48\" needs a unit"),
        (RING.replace("record size 48 B", "record size 48 words"), "needs a unit"),
        (RING.replace("sectors 8", "sectors NaN"), "line 9"),
        (RING.replace("sectors 8", "sectors -1"), "below zero"),
        (RING.replace("sectors 8", "sectors 0"), "sectors is zero"),
        (RING.replace("sectors 8", "sectors 2.5"), "finer digits"),
        (RING.replace("sectors 8", "sectors"), "does not start with a known word"),
        (RING.replace("sectors 8", "sectors 1e30"), "larger than this command reads"),
        (RING.replace("sector size 4 KiB", "sector size 99999999999 KiB"), "larger than this command reads"),
        (RING.replace("layout ring", "layout tree"), "is not ring or in-place"),
        (RING.replace("keep records 432", "records 432"), "`records` is for in-place"),
        (INPLACE.replace("records 100", "keep records 100"), "`keep records` is for a ring"),
        (RING.replace("28800 days", "28800"), "needs a unit"),
        (RING.replace("28800 days", "0 days"), "not above zero"),
        (RING.replace("sector header 16 B", "sector header 4 KiB"), "not smaller than the sector"),
        (RING.replace("write size 8 B", "write size 0 B"), "write size is zero"),
        (RING.replace("writes per day 2000", "writes per day 0"), "not above zero"),
        (RING.replace("writes per day 2000", "writes per day 1,5"), "line 7"),
        (RING.replace("erase endurance 100000", "erase endurance 0"), "erase endurance is zero"),
    ];
    for k in ["layout", "record size", "writes per day", "sector size", "sectors", "erase endurance", "required life"] {
        let cut: String = RING.lines().filter(|l| !l.starts_with(k)).map(|l| format!("{l}\n")).collect();
        cases.push((cut, "is not in the file"));
    }
    for (text, want) in &cases {
        let (code, out, err) = fw("bad", text, &[]);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{text:?}: {err}");
        assert!(err.contains(want), "{text:?}: wanted {want:?}, got {err}");
    }
    assert_eq!(fw("opt", RING, &["--nope"]).0, Some(2));
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["flash-wear", "/no/such/file"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn json_has_the_answers() {
    let (code, out, _) = fw("json", RING, &["--json"]);
    assert_eq!(code, Some(0), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["exit"], 0);
    assert!(v["rows"].as_array().unwrap().iter().any(|r| r["what"] == "Years to wear-out" && r["answer"] == "PASS"));
}

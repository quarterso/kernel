//! Review of qa/close-kernel-2: the top of memory, and the project lock (busy, read-only, stale takeover).

use kernel::crash::program::{At, Program};
use kernel::project::{change_list_within, Busy};
use std::{fs, path::PathBuf, time::Duration};
/// A small ELF32 for Arm: .text at `addr` with `text`, a `$t` mark and a function `f` over all of it, and the extra
/// sections given (no flags, so they are debug information).
fn elf(addr: u32, text: &[u8], extra: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut strtab = vec![0u8];
    let mut name = |s: &str, t: &mut Vec<u8>| {
        let at = t.len() as u32;
        t.extend(s.bytes().chain([0]));
        at
    };
    let (t_name, f_name) = (name("$t", &mut strtab), name("f", &mut strtab));
    let mut sym = vec![0u8; 16];
    for (n, value, size, info) in [(t_name, addr, 0u32, 0u8), (f_name, addr | 1, text.len() as u32, 0x12)] {
        for v in [n, value, size] {
            sym.extend(v.to_le_bytes());
        }
        sym.extend([info, 0]);
        sym.extend(1u16.to_le_bytes());
    }
    // (name, type, flags, addr, data, link, info, entsize)
    let mut secs: Vec<(String, u32, u32, u32, Vec<u8>, u32, u32, u32)> = vec![(".text".into(), 1, 6, addr, text.to_vec(), 0, 0, 0)];
    let n = 2 + extra.len() as u32;
    secs.push((".symtab".into(), 2, 0, 0, sym, n + 1 - 0, 1, 16));
    for (nm, d) in extra {
        secs.push((nm.to_string(), 1, 0, 0, d.clone(), 0, 0, 0));
    }
    secs.push((".strtab".into(), 3, 0, 0, strtab, 0, 0, 0));
    let symtab_link = secs.len() as u32; // index of .strtab (the null section is 0)
    secs[1].5 = symtab_link;
    let mut shstr = vec![0u8];
    let names: Vec<u32> = secs.iter().map(|s| name(&s.0, &mut shstr)).collect();
    let shname = name(".shstrtab", &mut shstr);
    let mut body = vec![0u8; 52];
    let mut rows = vec![0u8; 40];
    let mut row = |rows: &mut Vec<u8>, body: &mut Vec<u8>, n: u32, ty: u32, fl: u32, a: u32, d: &[u8], link: u32, info: u32, ent: u32| {
        let off = body.len() as u32;
        body.extend(d);
        for v in [n, ty, fl, a, off, d.len() as u32, link, info, 1, ent] {
            rows.extend(v.to_le_bytes());
        }
    };
    for (i, s) in secs.iter().enumerate() {
        row(&mut rows, &mut body, names[i], s.1, s.2, s.3, &s.4, s.5, s.6, s.7);
    }
    let shs = shstr.clone();
    row(&mut rows, &mut body, shname, 3, 0, 0, &shs, 0, 0, 0);
    let count = secs.len() as u16 + 2;
    let mut head = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0\x02\0\x28\0\x01\0\0\0\0\0\0\0\0\0\0\0".to_vec();
    head.extend((body.len() as u32).to_le_bytes());
    head.extend([0, 0, 0, 5, 52, 0, 32, 0, 0, 0, 40, 0]);
    head.extend([count.to_le_bytes(), (count - 1).to_le_bytes()].concat());
    body[..52].copy_from_slice(&head);
    [body, rows].concat()
}


fn nops_then_wide() -> Vec<u8> {
    let mut t = [0x00u8, 0xbf].repeat(30);
    t.extend([0x00, 0xf0, 0x00, 0xf8]);
    t
}

fn temp(n: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rck2-{n}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// The very last byte of memory is not code and no part: Nowhere. The last 32-bit instruction is Instruction at its start.
#[test]
fn the_last_byte_of_memory_stays_nowhere_and_the_last_instruction_starts_there() {
    let p = Program::read("top", elf(0xffff_ffc0, &nops_then_wide(), &[])).unwrap();
    assert_eq!(p.at(0xffff_fffc), At::Instruction);
    assert_eq!(p.at(0xffff_fffe), At::Inside);
    assert_eq!(p.at(0xffff_ffff), At::Nowhere);
    assert_eq!(p.at(0xffff_fffa), At::Instruction);
    // Code ending below the top still works.
    let q = Program::read("low", elf(0xffff_ff00, &nops_then_wide(), &[])).unwrap();
    assert_eq!(q.at(0xffff_ff3e), At::Inside);
    assert_eq!(q.at(0xffff_ff40), At::Nowhere);
}

/// A read-only folder: nothing can be lost (nothing was there to write), but the message says "busy in another window".
/// This asserts the RIGHT behaviour (not Busy); it fails today, and shows a misleading message only.
#[cfg(unix)]
#[test]
fn a_read_only_folder_is_not_called_busy() {
    use std::os::unix::fs::PermissionsExt;
    let d = temp("ro");
    let file = d.join("kept.json");
    fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
    let writable = fs::write(d.join("probe"), "").is_ok(); // running as root ignores the mode
    let got = change_list_within(&file, 10, Duration::from_millis(100), |l| l);
    fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
    if writable {
        eprintln!("running as root: read-only cannot be shown");
        return;
    }
    assert_ne!(got, Err(Busy), "a read-only folder is reported as 'busy in another window'");
}

/// A stale-looking lock that its holder still uses (a window that was stopped for over ten seconds, such as a laptop
/// that slept): a second window takes it over and both run their change at once, so one addition is lost.
#[test]
fn a_takeover_does_not_steal_a_lock_whose_holder_is_still_working() {
    let d = temp("steal");
    let file = d.join("kept.json");
    let (a, b) = (d.join("a"), d.join("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let (fa, fb, pa, pb) = (file.clone(), file.clone(), a.clone(), b.clone());
    let ta = std::thread::spawn(move || {
        change_list_within(&fa, 10, Duration::from_secs(60), |mut l| {
            std::thread::sleep(Duration::from_secs(13)); // stalled while holding the lock
            l.push(pa);
            l
        })
    });
    std::thread::sleep(Duration::from_secs(1));
    let tb = std::thread::spawn(move || change_list_within(&fb, 10, Duration::from_secs(60), |mut l| { l.push(pb); l }));
    let (ra, rb) = (ta.join().unwrap(), tb.join().unwrap());
    let kept = fs::read_to_string(&file).unwrap();
    assert!(ra.is_ok() && rb.is_ok());
    let kept: Vec<PathBuf> = serde_json::from_str(&kept).unwrap();
    assert!(kept.contains(&a) && kept.contains(&b), "an addition was lost: {kept:?}");
    fs::remove_dir_all(d).unwrap();
}

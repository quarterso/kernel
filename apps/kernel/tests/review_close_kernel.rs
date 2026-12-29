//! Review of qa/close-kernel: code at the top of memory and a hostile DWARF64 ranges offset, through the public Program.

use kernel::crash::program::{At, Program};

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

/// The last four bytes of memory hold a 32-bit instruction that the symbol table places there ($t at the start, f over
/// all of it). 0xfffffffe is in the middle of it: the ELF does tell where instructions begin, so the answer is Inside.
/// The patch's checked_add gives up at the top and says Code, "the ELF does not tell where the instructions begin".
#[test]
fn the_middle_of_the_last_instruction_below_the_top_of_memory_is_inside_it() {
    let p = Program::read("top", elf(0xffff_ffc0, &nops_then_wide(), &[])).unwrap();
    assert_eq!(p.at(0xffff_fffc), At::Instruction);
    assert_eq!(p.at(0xffff_fffe), At::Inside, "the ELF tells where instructions begin here (a $t mark and a function)");
}

/// A DWARF64 unit with low_pc 0 and a ranges offset at the top of the address space, in a real ELF with code at 0x100.
fn hostile(at: u64) -> Vec<u8> {
    let mut body = vec![4, 0];
    body.extend(0u64.to_le_bytes());
    body.push(4);
    body.push(1);
    body.extend(0u32.to_le_bytes());
    body.extend(at.to_le_bytes());
    body.push(0);
    let mut info = vec![0xff, 0xff, 0xff, 0xff];
    info.extend((body.len() as u64).to_le_bytes());
    info.extend(body);
    let abbrev = vec![1, 0x11, 1, 0x11, 1, 0x55, 0x17, 0, 0, 0];
    elf(0x100, &[0x00, 0xbf].repeat(32), &[(".debug_info", info), (".debug_abbrev", abbrev), (".debug_ranges", vec![0; 16]), (".debug_line", vec![])])
}

/// A hostile ranges offset is refused quietly in the walk for dropped functions, but a lookup there must still say that
/// the debug information is damaged, and show no function and line as if they were read.
#[test]
fn a_hostile_ranges_offset_is_told_to_the_user_and_no_line_is_claimed() {
    for at in [u64::MAX - 7, u64::MAX, 1 << 63] {
        let p = Program::read("h", hostile(at)).unwrap();
        for place in p.places(&[0x100, 0x102]) {
            assert!(place.frames.is_empty(), "{place:?}");
            assert!(place.why.contains("damaged"), "{at:#x}: the user is not told: {place:?}");
        }
    }
}

/// The Zephyr dump the unit test of coredump.rs makes: header, architecture block, one memory block at sp.
fn zephyr_log(regs: &[u32], sp: u32, stack: &[u32]) -> String {
    let mut b: Vec<u8> = b"ZE".to_vec();
    b.extend(2u16.to_le_bytes());
    b.extend(3u16.to_le_bytes());
    b.extend([5, 0]);
    b.extend(0u32.to_le_bytes());
    b.push(b'A');
    b.extend(2u16.to_le_bytes());
    b.extend(((regs.len() * 4) as u16).to_le_bytes());
    regs.iter().for_each(|r| b.extend(r.to_le_bytes()));
    b.push(b'M');
    b.extend(1u16.to_le_bytes());
    b.extend(sp.to_le_bytes());
    b.extend((sp + 4 * stack.len() as u32).to_le_bytes());
    stack.iter().for_each(|w| b.extend(w.to_le_bytes()));
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let lines: Vec<String> = hex.as_bytes().chunks(64).map(|c| format!("#CD:{}", std::str::from_utf8(c).unwrap())).collect();
    format!("*** Booting Zephyr ***\nE: >>> ZEPHYR FATAL ERROR 0\n#CD:BEGIN#\n{}\n#CD:END#\n", lines.join("\n"))
}

/// The note on sp has to reach the user in the words of the text and in the report page, not only sit in `notes`.
#[test]
fn the_zephyr_sp_note_reaches_the_text_and_the_report() {
    use kernel::crash::{coredump, look, say};
    let mut regs = vec![0x080000dc, 0x080000bc, 0x706d6574, 0, 0, 0x08000077, 0x08000050, 0x21000000, 0x20004fd0];
    regs.extend((4..12).map(|r| r as u32));
    let c = coredump::zephyr(&zephyr_log(&regs, 0x20004fd0, &[0x080000dc, 0x080000bc, 0x706d6574])).unwrap();
    let a = look(&c, None, None, &[]);
    let text = say::words(&c, &a, None);
    assert!(text.contains("exception frame"), "{text}");
    let page = format!("{:?}", say::report(&c, &a, None, "", "x"));
    assert!(page.contains("exception frame"), "the report page does not carry the note on sp");
}

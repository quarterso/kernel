//! Review of main (audit-a): the same small program written in all four ELF forms (32 and 64 bits, both byte orders)
//! must read the same. Tonight's review only held 32-bit little-endian files made by hand.

use quarter_elf_size::*;

fn put(out: &mut Vec<u8>, n: u64, size: usize, big: bool) {
    let b = n.to_le_bytes();
    let mut b = b[..size].to_vec();
    if big {
        b.reverse();
    }
    out.extend(b);
}

/// A program with .text (16 bytes at 0x1000), .bss (64 bytes at 0x2000), and two symbols: the function `main` at 0x1000
/// (8 bytes) and the object `buf` at 0x2000 (64 bytes). Machine 43 (SPARC V9): no Thumb bit.
fn program(wide: bool, big: bool) -> Vec<u8> {
    let l = if wide { 8 } else { 4 };
    let header = if wide { 64 } else { 52 };
    let mut out = vec![0u8; header];
    out[..4].copy_from_slice(b"\x7fELF");
    out[4] = if wide { 2 } else { 1 };
    out[5] = if big { 2 } else { 1 };
    out[6] = 1;
    // .text bytes
    let text_at = out.len() as u64;
    out.extend([0x90u8; 16]);
    // .strtab
    let strtab_at = out.len() as u64;
    let strtab = b"\0main\0buf\0";
    out.extend(strtab);
    // .shstrtab
    let shstr_at = out.len() as u64;
    let shstr = b"\0.text\0.bss\0.symtab\0.strtab\0.shstrtab\0";
    out.extend(shstr);
    while out.len() % 8 != 0 {
        out.push(0);
    }
    // .symtab: null, main, buf
    let symtab_at = out.len() as u64;
    let each = if wide { 24 } else { 16 };
    let syms: [(u32, u64, u64, u8, u16); 3] = [(0, 0, 0, 0, 0), (1, 0x1000, 8, 0x12, 1), (6, 0x2000, 64, 0x11, 2)];
    for (name, value, size, info, shndx) in syms {
        put(&mut out, name.into(), 4, big);
        if wide {
            out.push(info);
            out.push(0);
            put(&mut out, shndx.into(), 2, big);
            put(&mut out, value, 8, big);
            put(&mut out, size, 8, big);
        } else {
            put(&mut out, value, 4, big);
            put(&mut out, size, 4, big);
            out.push(info);
            out.push(0);
            put(&mut out, shndx.into(), 2, big);
        }
    }
    while out.len() % 8 != 0 {
        out.push(0);
    }
    let sh_at = out.len() as u64;
    // (name, type, flags, addr, offset, size, link, info, align, entsize)
    let sections: [(u32, u32, u64, u64, u64, u64, u32, u32, u64, u64); 6] = [
        (0, 0, 0, 0, 0, 0, 0, 0, 0, 0),
        (1, 1, 6, 0x1000, text_at, 16, 0, 0, 4, 0),
        (7, 8, 3, 0x2000, text_at, 64, 0, 0, 8, 0),
        (12, 2, 0, 0, symtab_at, 3 * each, 4, 1, 8, each),
        (20, 3, 0, 0, strtab_at, strtab.len() as u64, 0, 0, 1, 0),
        (28, 3, 0, 0, shstr_at, shstr.len() as u64, 0, 0, 1, 0),
    ];
    for (name, kind, flags, addr, offset, size, link, info, align, entsize) in sections {
        put(&mut out, name.into(), 4, big);
        put(&mut out, kind.into(), 4, big);
        put(&mut out, flags, l, big);
        put(&mut out, addr, l, big);
        put(&mut out, offset, l, big);
        put(&mut out, size, l, big);
        put(&mut out, link.into(), 4, big);
        put(&mut out, info.into(), 4, big);
        put(&mut out, align, l, big);
        put(&mut out, entsize, l, big);
    }
    let mut h = vec![];
    put(&mut h, 2, 2, big); // e_type
    put(&mut h, 43, 2, big); // e_machine
    put(&mut h, 1, 4, big); // e_version
    put(&mut h, 0x1000, l, big); // e_entry
    put(&mut h, 0, l, big); // e_phoff
    put(&mut h, sh_at, l, big); // e_shoff
    put(&mut h, 0, 4, big); // e_flags
    put(&mut h, header as u64, 2, big); // e_ehsize
    put(&mut h, if wide { 56 } else { 32 }, 2, big); // e_phentsize
    put(&mut h, 0, 2, big); // e_phnum
    put(&mut h, if wide { 64 } else { 40 }, 2, big); // e_shentsize
    put(&mut h, 6, 2, big); // e_shnum
    put(&mut h, 5, 2, big); // e_shstrndx
    out[16..16 + h.len()].copy_from_slice(&h);
    out
}

#[test]
fn all_four_forms_of_elf_read_the_same() {
    for (wide, big) in [(false, false), (false, true), (true, false), (true, true)] {
        let e = Elf::read(&program(wide, big)).unwrap_or_else(|x| panic!("wide {wide} big {big}: {x}"));
        let form = format!("wide {wide} big {big}");
        assert_eq!((e.bits, e.big_endian, e.machine, e.entry), (if wide { 64 } else { 32 }, big, 43, 0x1000), "{form}");
        let s: Vec<(&str, Class, u64, u64)> = e.sections.iter().map(|s| (s.name.as_str(), s.class, s.address, s.size)).collect();
        assert_eq!(&s[..2], &[(".text", Class::Code, 0x1000, 16), (".bss", Class::Zero, 0x2000, 64)], "{form}");
        let y: Vec<(&str, u64, u64, What, Binding, Option<usize>)> = e.symbols.iter().map(|s| (s.name.as_str(), s.address, s.size, s.what, s.binding, s.section)).collect();
        assert_eq!(y, [("main", 0x1000, 8, What::Function, Binding::Global, Some(0)), ("buf", 0x2000, 64, What::Object, Binding::Global, Some(1))], "{form}");
        assert_eq!(berkeley(&e), Berkeley { text: 16, data: 0, bss: 64 }, "{form}");
        assert_eq!(e.notes, Vec::<String>::new(), "{form}");
    }
}

/// A hostile table of sections that starts past the end, and one whose count needs the first section, must be refused
/// in words, not panic.
#[test]
fn hostile_tables_are_refused_without_a_panic() {
    for (wide, big) in [(false, true), (true, false), (true, true)] {
        let good = program(wide, big);
        let l = if wide { 8 } else { 4 };
        let shoff = if wide { 40 } else { 32 };
        let mut past = good.clone();
        let mut v = vec![];
        put(&mut v, u64::MAX - 3, l, big);
        past[shoff..shoff + l].copy_from_slice(&v);
        assert!(Elf::read(&past).is_err());
        // e_shnum 0: the count is in the size of section 0, which is 0 here.
        let mut zero = good.clone();
        let at = if wide { 60 } else { 48 };
        zero[at..at + 2].copy_from_slice(&[0, 0]);
        let e = Elf::read(&zero).unwrap();
        assert!(e.sections.is_empty());
        // A symbol table that claims 2^40 bytes.
        let mut huge = good.clone();
        let sh_at = u64::from_le_bytes({
            let mut b = [0u8; 8];
            let raw = &good[shoff..shoff + l];
            if big { raw.iter().rev().enumerate().for_each(|(i, x)| b[i] = *x) } else { b[..l].copy_from_slice(raw) }
            b
        }) as usize;
        let each = if wide { 64 } else { 40 };
        let size_at = sh_at + 3 * each + if wide { 32 } else { 20 };
        let mut v = vec![];
        put(&mut v, 1 << 40, l, big);
        huge[size_at..size_at + l].copy_from_slice(&v);
        let _ = Elf::read(&huge);
    }
}

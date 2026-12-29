//! What a second look found: numbers that were wrong, and small files that took a lot of memory.

use quarter_elf_size::*;

/// A little-endian 32-bit program. Sections are (type, flags, address, size), all with bytes at the start of the file;
/// symbols are (value, size, info, section). Names are left out, but for the symbols, which are all called `x`.
fn made(sections: &[(u32, u32, u32, u32)], symbols: &[(u32, u32, u8, u16)]) -> Vec<u8> {
    let mut out = vec![0u8; 52];
    out[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    out[16] = 2;
    let names_at = out.len() as u32;
    out.extend(b"\0x\0\0");
    let symbols_at = out.len() as u32;
    out.extend([0; 16]);
    for (value, size, info, section) in symbols {
        [1, *value, *size].iter().for_each(|n: &u32| out.extend(n.to_le_bytes()));
        out.extend([*info, 0]);
        out.extend(section.to_le_bytes());
    }
    let at = out.len() as u32;
    let count = sections.len() as u32;
    let mut put = |n: [u32; 10]| n.iter().for_each(|n| out.extend(n.to_le_bytes()));
    put([0; 10]);
    sections.iter().for_each(|(kind, flags, address, size)| put([0, *kind, *flags, *address, 0, *size, 0, 0, 4, 0]));
    put([0, 2, 0, 0, symbols_at, 16 * (symbols.len() as u32 + 1), count + 2, 0, 4, 16]);
    put([0, 3, 0, 0, names_at, 4, 0, 0, 1, 0]);
    out[32..36].copy_from_slice(&at.to_le_bytes());
    out[46..48].copy_from_slice(&40u16.to_le_bytes());
    out[48..50].copy_from_slice(&(count as u16 + 3).to_le_bytes());
    out
}

#[test]
fn start_lists_in_flash_are_not_ram() {
    // Firmware with no .data: 8 of code, 4 of .init_array (type 14, flagged as writable) in flash, 16 zeros in RAM.
    let code = (1, 6, 0x0800_0000, 8);
    let zeros = (8, 3, 0x2000_0000, 16);
    let e = Elf::read(&made(&[code, (14, 3, 0x0800_0008, 4), zeros], &[])).unwrap();
    assert_eq!((total(&e).flash, total(&e).ram), (12, 16));
    // Other writable data still counts where it lies.
    let e = Elf::read(&made(&[code, (1, 3, 0x0800_0008, 4), zeros], &[])).unwrap();
    assert_eq!((total(&e).flash, total(&e).ram), (12, 20));
}

#[test]
fn thread_local_symbols_claim_their_bytes() {
    // .tdata with 8 bytes and .tbss with 12. Symbols of type 6 count from the beginning of .tdata.
    let sections = [(1, 0x403, 0x1000, 8), (8, 0x403, 0x1008, 12)];
    let e = Elf::read(&made(&sections, &[(4, 4, 0x16, 1), (8, 12, 0x16, 2)])).unwrap();
    assert_eq!(e.symbols.iter().map(|s| s.address).collect::<Vec<_>>(), [0x1004, 0x1008]);
    assert_eq!(e.unnamed()[..2], [4, 0]);
}

#[test]
fn a_map_with_too_many_sections_is_refused() {
    let text = |n| format!("Linker script and memory map\n{}", ".a 0x0 0x1\n".repeat(n));
    assert_eq!(Map::read(&text(200_000)).unwrap().sections.len(), 200_000);
    assert!(Map::read(&text(200_001)).unwrap_err().contains("not read"));
}

#[test]
fn stack_files_have_a_limit_together() {
    let base = std::env::temp_dir().join(format!("quarter-elf-size-all-{}", std::process::id()));
    std::fs::create_dir_all(&base).unwrap();
    // Files with a hole in them take no room on the disk. 16 of 16 MiB are read, and the others are one note.
    for i in 0..20 {
        std::fs::File::create(base.join(format!("{i}.su"))).unwrap().set_len(16 << 20).unwrap();
    }
    let s = Stacks::folder(&base);
    std::fs::remove_dir_all(&base).unwrap();
    let s = s.unwrap();
    assert_eq!((s.files, s.notes.len()), (16, 2), "{:?}", s.notes);
    assert!(s.notes[0].contains("256 MiB together"), "{:?}", s.notes);
}

#[test]
fn a_stack_file_with_too_many_functions_is_cut() {
    let text: String = (0..500_001).map(|i| format!("{i}\t1\tstatic\n")).collect();
    let s = Stacks::read(&text);
    assert_eq!((s.frames.len(), s.notes.len()), (500_000, 1));
}

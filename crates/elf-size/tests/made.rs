//! Files made by hand, for what the real ones do not show: both byte orders and widths, more sections than fit in the
//! header, names that lie, and folders with traps.

use quarter_elf_size::*;

struct Maker {
    wide: bool,
    big: bool,
    out: Vec<u8>,
}

impl Maker {
    fn put(&mut self, n: u64, size: usize) {
        let b = n.to_be_bytes();
        let mut b = b[8 - size..].to_vec();
        if !self.big {
            b.reverse();
        }
        self.out.extend(b);
    }
    fn long(&mut self, n: u64) {
        self.put(n, if self.wide { 8 } else { 4 });
    }
    #[allow(clippy::too_many_arguments)]
    fn section(&mut self, name: u64, kind: u64, flags: u64, at: u64, offset: u64, size: u64, link: u64, each: u64) {
        self.put(name, 4);
        self.put(kind, 4);
        [flags, at, offset, size].into_iter().for_each(|n| self.long(n));
        self.put(link, 4);
        self.put(0, 4);
        self.long(4);
        self.long(each);
    }
    fn symbol(&mut self, name: u64, at: u64, size: u64, info: u64, section: u64) {
        self.put(name, 4);
        if self.wide {
            self.put(info, 1);
            self.put(0, 1);
            self.put(section, 2);
            self.long(at);
            self.long(size);
        } else {
            self.long(at);
            self.long(size);
            self.put(info, 1);
            self.put(0, 1);
            self.put(section, 2);
        }
    }
}

const NAMES: &[u8] = b"\0.text\0.data\0.bss\0f\0a.c\0x\0$t\0alias\0";

/// .text with 8 bytes at 0x1000, .data with 4 at 0x2000 that is stored at 0x1008, .bss with 16 at 0x2004.
fn made(wide: bool, big: bool, extended: bool) -> Vec<u8> {
    let mut m = Maker { wide, big, out: Vec::new() };
    let (head, segment, section, symbol) = if wide { (64, 56, 64, 24) } else { (52, 32, 40, 16) };
    let names_at = head + 2 * segment;
    let bytes_at = names_at + NAMES.len() as u64;
    let symbols_at = bytes_at + 12;
    let sections_at = symbols_at + 7 * symbol;
    m.out.extend([0x7f, b'E', b'L', b'F', if wide { 2 } else { 1 }, if big { 2 } else { 1 }, 1]);
    m.out.resize(16, 0);
    m.put(2, 2);
    m.put(40, 2);
    m.put(1, 4);
    [0x1001, head, sections_at].into_iter().for_each(|n| m.long(n));
    m.put(0, 4);
    for n in [head, segment, if extended { 0xffff } else { 2 }, section, if extended { 0 } else { 6 }, if extended { 0xffff } else { 5 }] {
        m.put(n, 2);
    }
    for (offset, at, load, stored, size) in [(bytes_at, 0x1000, 0x1000, 8, 8), (bytes_at + 8, 0x2000, 0x1008, 4, 20)] {
        m.put(1, 4);
        if wide {
            m.put(6, 4);
        }
        [offset, at, load, stored, size].into_iter().for_each(|n| m.long(n));
        if !wide {
            m.put(6, 4);
        }
        m.long(4);
    }
    m.out.extend(NAMES);
    m.out.extend([0xaa; 12]);
    m.symbol(0, 0, 0, 0, 0);
    m.symbol(20, 0, 0, 4, 0xfff1); // the file a.c
    m.symbol(26, 0x1000, 0, 0, 1); // $t
    m.symbol(24, 0x2004, 16, 1, 3); // x, local
    m.symbol(18, 0x1001, 6, 0x12, 1); // f, a Thumb function
    m.symbol(29, 0x1001, 6, 0x22, 1); // a weak name for the same
    m.symbol(18, 0, 0, 0x10, 0); // undefined
    m.section(0, 0, 0, 0, 0, if extended { 6 } else { 0 }, if extended { 5 } else { 0 }, 0);
    if extended {
        // sh_info of the first section is the number of segments.
        let at = m.out.len() - if wide { 20 } else { 12 };
        let n = if big { 2u32.to_be_bytes() } else { 2u32.to_le_bytes() };
        m.out[at..at + 4].copy_from_slice(&n);
    }
    m.section(1, 1, 6, 0x1000, bytes_at, 8, 0, 0);
    m.section(7, 1, 3, 0x2000, bytes_at + 8, 4, 0, 0);
    m.section(13, 8, 3, 0x2004, bytes_at + 12, 16, 0, 0);
    m.section(0, 2, 0, 0, symbols_at, 7 * symbol, 5, symbol);
    m.section(0, 3, 0, 0, names_at, NAMES.len() as u64, 0, 0);
    m.out
}

#[test]
fn all_forms_of_elf_say_the_same() {
    for (wide, big, extended) in [(false, false, false), (false, true, true), (true, false, true), (true, true, false)] {
        let e = Elf::read(&made(wide, big, extended)).unwrap();
        assert_eq!((e.bits, e.big_endian, e.entry), (if wide { 64 } else { 32 }, big, 0x1001));
        let s: Vec<_> = e.sections.iter().take(3).map(|s| (s.name.as_str(), s.class, s.address, s.load, s.size)).collect();
        assert_eq!(
            s,
            [
                (".text", Class::Code, 0x1000, 0x1000, 8),
                (".data", Class::Data, 0x2000, 0x1008, 4),
                (".bss", Class::Zero, 0x2004, 0x2004, 16)
            ]
        );
        // Flash: 8 of code and 4 that are copied. RAM: those 4 and 16 zeros.
        assert_eq!(total(&e), Use { code: 8, constant: 0, data: 4, zero: 16, flash: 12, ram: 20 });
        let names: Vec<_> = e.symbols.iter().map(|s| (s.name.as_str(), s.address, s.size, s.file.as_deref())).collect();
        assert_eq!(names, [("x", 0x2004, 16, Some("a.c")), ("f", 0x1000, 6, None), ("alias", 0x1000, 6, None)]);
        assert_eq!(e.pieces().iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["f", "x"]);
        assert_eq!(e.unnamed()[..3], [2, 4, 0]);

        let flash = Region::parse("FLASH=0x1000+10").unwrap();
        let (full, outside) = region_use(&e, &[flash, Region::parse("RAM = 0x2000 + 1K").unwrap()]);
        assert_eq!((full[0].used, full[0].reach, full[0].over), (12, 12, 2));
        assert_eq!((full[1].used, full[1].reach, full[1].over, outside.len()), (20, 20, 0, 0));
        assert_eq!(full[1].percent(), Some(20.0 / 1024.0 * 100.0));
    }
}

#[test]
fn sections_outside_of_the_memories_are_named() {
    let e = Elf::read(&made(false, false, false)).unwrap();
    let (_, outside) = region_use(&e, &[Region::parse("FLASH=0x1000+1K").unwrap()]);
    assert_eq!(outside, [".data", ".bss"]);
}

#[test]
fn memories_as_typed() {
    let r = Region::parse("FLASH=0x08000000+512K").unwrap();
    assert_eq!((r.name.as_str(), r.origin, r.length), ("FLASH", 0x0800_0000, 524_288));
    assert_eq!(Region::parse("R=0x0+1M").unwrap().length, 1_048_576);
    for bad in ["", "FLASH", "=1+2", "A=1", "A=x+1", "A=1+99999999999999999999", "A=1+18446744073709551615K"] {
        assert!(Region::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn what_is_no_elf_is_refused() {
    assert!(Elf::read(b":10010000214601360121470136007EFE09D2190140").unwrap_err().contains(".hex"));
    for bad in [&b""[..], b"\x7fELF", b"\x7fELF\x03\x01", b"\x7fELF\x01\x01\x01"] {
        assert!(Elf::read(bad).is_err());
    }
}

#[test]
fn numbers_that_lie_are_refused_quickly() {
    // A count of sections that nobody has. In a 64-bit file sh_size of the first section is 32 bytes into it.
    let good = made(true, false, true);
    let sections_at = u64::from_le_bytes(good[40..48].try_into().unwrap()) as usize;
    let mut bad = good.clone();
    bad[sections_at + 32..sections_at + 40].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(Elf::read(&bad).unwrap_err().contains("not read"));
    // The table of sections at the very end of the numbers.
    let mut bad = good.clone();
    bad[40..48].copy_from_slice(&(u64::MAX - 3).to_le_bytes());
    assert!(Elf::read(&bad).is_err());
    // A .bss as large as the numbers go.
    let mut bad = good;
    bad[sections_at + 3 * 64 + 32..][..8].copy_from_slice(&u64::MAX.to_le_bytes());
    let e = Elf::read(&bad).unwrap();
    assert_eq!(total(&e).zero, u64::MAX);
    let (full, _) = region_use(&e, &[Region { name: "RAM".into(), origin: 0x2000, length: 1024 }]);
    assert_eq!(full[0].over, u64::MAX - 0x2000 - 1024);
}

#[test]
fn many_symbols_with_one_long_name_do_not_fill_the_memory() {
    // 200 000 symbols that all point at a name of 4096 letters and more would be 800 MB.
    let mut m = Maker { wide: false, big: false, out: made(false, false, false)[..52].to_vec() };
    let count = 200_000u64;
    let names_at = 52;
    m.out.push(0);
    m.out.extend([b'a'; 5000]);
    let symbols_at = m.out.len() as u64;
    (0..count).for_each(|_| m.symbol(1, 0, 4, 0x11, 1));
    let sections_at = m.out.len() as u64;
    m.section(0, 0, 0, 0, 0, 0, 0, 0);
    m.section(0, 2, 0, 0, symbols_at, count * 16, 2, 16);
    m.section(0, 3, 0, 0, names_at, 5001, 0, 0);
    m.out[32..36].copy_from_slice(&(sections_at as u32).to_le_bytes());
    m.out[44..46].copy_from_slice(&0u16.to_le_bytes());
    m.out[48..52].copy_from_slice(&[3, 0, 2, 0]);
    assert!(Elf::read(&m.out).unwrap_err().contains("too long"));
}

#[test]
fn names_that_a_compiler_numbers() {
    for (name, plain) in [
        ("count.1234", "count"),
        ("memcpy", "memcpy"),
        ("send.constprop.0", "send.constprop"),
        ("send.part.0.isra.1", "send.part.isra"),
        ("run.llvm.9876543210", "run"),
        ("table.lto_priv.3", "table"),
        ("start.cold", "start.cold"),
        ("_ZN4core3fmt5Write17h0123456789abcdefE", "_ZN4core3fmt5WriteE"),
        ("_ZN4core3fmt5Write17h0123456789abcdefE.llvm.12", "_ZN4core3fmt5WriteE"),
        ("_ZN4mainE", "_ZN4mainE"),
        ("", ""),
        ("_ZNéééééééééE", "_ZNéééééééééE"),
    ] {
        assert_eq!(plain_name(name), plain);
    }
}

#[test]
fn places_in_stack_files() {
    let s = Stacks::read(
        "C:\\work\\a.c:12:5:start\t40\tstatic\nsrc/b.cpp:7:int ns::run(int)\t8\tdynamic,bounded\r\nmade_by_gcc\t16\tstatic\nnonsense\nx.c:1:f\t-4\tstatic\n\n",
    );
    let f: Vec<_> = s.frames.iter().map(|f| (f.path.as_str(), f.line, f.function.as_str(), f.bytes)).collect();
    assert_eq!(
        f,
        [
            ("C:\\work\\a.c", Some(12), "start", 40),
            ("", None, "made_by_gcc", 16),
            ("src/b.cpp", Some(7), "int ns::run(int)", 8)
        ]
    );
    assert_eq!(s.notes, ["2 lines were not understood and left out."]);
}

#[test]
fn a_folder_of_stack_files() {
    let base = std::env::temp_dir().join(format!("quarter-elf-size-{}", std::process::id()));
    let (inside, outside) = (base.join("build"), base.join("outside"));
    std::fs::create_dir_all(inside.join("deep/er")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(inside.join("a.su"), "a.c:1:2:f\t8\tstatic\ninc.h:3:4:g\t4\tstatic\n").unwrap();
    std::fs::write(inside.join("deep/er/b.su"), "b.c:1:2:h\t24\tstatic\ninc.h:3:4:g\t4\tstatic\n").unwrap();
    std::fs::write(inside.join("b.txt"), "no.c:1:2:no\t24\tstatic\n").unwrap();
    std::fs::write(outside.join("secret.su"), "secret.c:1:2:secret\t99\tstatic\n").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, inside.join("out")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.su"), inside.join("link.su")).unwrap();
        std::os::unix::fs::symlink(&inside, inside.join("round")).unwrap();
    }
    let s = Stacks::folder(&inside);
    let none = Stacks::folder(&base.join("nowhere"));
    std::fs::remove_dir_all(&base).unwrap();
    let s = s.unwrap();
    assert_eq!(s.frames.iter().map(|f| (f.function.as_str(), f.bytes)).collect::<Vec<_>>(), [("h", 24), ("f", 8), ("g", 4)]);
    assert_eq!((s.files, s.notes.len()), (2, 0));
    assert!(none.is_err());
}

#[test]
fn a_map_in_neither_form_is_refused() {
    assert!(Map::read("Component: ARM Compiler 6.16 Tool: armlink").unwrap_err().contains("Keil"));
    assert!(Map::read("").is_err());
}

#[test]
fn files_with_spaces_and_colons() {
    let gnu = "Linker script and memory map\n\n.text 0x0 0x30\n .text.f 0x0 0x10 C:/my work/a b.o\n .text.very_long_one\n                0x10 0x18 C:/my work/lib c.a(d.o)\n                0x10                f\n *fill* 0x28 0x8 \n";
    let lld = "     VMA      LMA     Size Align Out     In      Symbol\n       0        0       30     4 .text\n       0        0       10     4         C:/my work/a b.o:(.text.f)\n       0        0       10     1                 ns::f(int):(x)\n      10       10       18     4         C:/my work/lib c.a(d.o):(.text.very_long_one)\n";
    for text in [gnu, lld] {
        let m = Map::read(text).unwrap();
        assert_eq!(m.files, ["C:/my work/a b.o", "C:/my work/lib c.a(d.o)"]);
        let f = files_of_map(&m);
        assert_eq!(f.files.iter().map(|x| x.bytes.code).collect::<Vec<_>>(), [0x18, 0x10]);
        assert_eq!((f.rest.code, f.files[0].library()), (8, Some("C:/my work/lib c.a")));
    }
}

/// On an AVR the EEPROM stands at 0x810000 in the ELF. It is stored in the file, and takes no flash and no RAM.
#[test]
fn the_eeprom_of_an_avr_is_not_flash() {
    let mut b = made(false, false, false);
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    let sections_at = word(&b, 32);
    b[18] = 83;
    // The second segment and the second section, .data, go to where .eeprom stands: address and load are the same.
    for at in [52 + 32 + 8, 52 + 32 + 12, sections_at + 2 * 40 + 12] {
        b[at..at + 4].copy_from_slice(&0x81_0000u32.to_le_bytes());
    }
    let e = Elf::read(&b).unwrap();
    assert_eq!(e.processor(), "AVR");
    let s = &e.sections[1];
    assert_eq!((s.address, s.load, s.size, s.flash, s.ram), (0x81_0000, 0x81_0000, 4, false, false));
    let u = total(&e);
    assert_eq!((u.flash, u.ram), (8, 16));
    // `size` counts it as data, and so does the sum that is made by its rule.
    assert_eq!(berkeley(&e).data, 4);
}

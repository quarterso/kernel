//! Programs of real compilers and linkers, held against what `size`, `nm`, `readelf` and `ld --print-memory-usage` say
//! of them. tests/data/make.sh builds them.

use std::path::{Path, PathBuf};

use quarter_elf_size::*;

const ALL: [&str; 6] = ["gnu-i386-v1", "gnu-i386-v2", "gnu-x64-v1", "lld-arm-v1", "lld-arm-v2", "lld-mips-v1"];

fn path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
}
fn text(name: &str) -> String {
    std::fs::read_to_string(path(name)).unwrap()
}
fn elf(name: &str) -> Elf {
    Elf::open(&path(&format!("{name}.elf"))).unwrap()
}
fn map(name: &str) -> Map {
    Map::open(&path(&format!("{name}.map"))).unwrap()
}
fn hex(s: &str) -> u64 {
    u64::from_str_radix(s.trim_start_matches("0x"), 16).unwrap()
}

#[test]
fn the_kind_of_program_is_known() {
    let e = elf("lld-arm-v1");
    assert_eq!((e.bits, e.big_endian, e.processor(), e.form), (32, false, "Arm".into(), Form::Program));
    let e = elf("lld-mips-v1");
    assert_eq!((e.bits, e.big_endian, e.processor()), (32, true, "MIPS".into()));
    let e = elf("gnu-x64-v1");
    assert_eq!((e.bits, e.big_endian, e.processor()), (64, false, "x86-64".into()));
    for name in ALL {
        assert_eq!(elf(name).notes, Vec::<String>::new(), "{name}");
    }
}

#[test]
fn sums_are_those_of_size() {
    for name in ALL {
        let said = text(&format!("{name}.size"));
        let n: Vec<u64> = said.lines().nth(1).unwrap().split_whitespace().take(3).map(|n| n.parse().unwrap()).collect();
        assert_eq!(berkeley(&elf(name)), Berkeley { text: n[0], data: n[1], bss: n[2] }, "{name}");
    }
}

#[test]
fn sections_are_those_of_size() {
    for name in ALL {
        let e = elf(name);
        let mut seen = 0;
        for line in text(&format!("{name}.sections")).lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            let (Some(n), [_, size, at]) = (w.first().filter(|n| n.starts_with('.')), &w[..]) else { continue };
            let s = e.sections.iter().find(|s| s.name == *n).unwrap();
            assert_eq!((s.size, s.address), (size.parse().unwrap(), at.parse().unwrap()), "{name} {n}");
            seen += 1;
        }
        assert!(seen >= 8, "{name}: {seen}");
    }
}

#[test]
fn symbols_are_those_of_nm() {
    for name in ALL {
        let e = elf(name);
        let mut seen = 0;
        for line in text(&format!("{name}.nm")).lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            let [at, size, kind, n] = w[..] else { continue };
            // This nm prints a Thumb function with its lowest bit, which is not a part of the address.
            let thumb = name.contains("arm") && "tT".contains(kind);
            let at = if thumb { hex(at) & !1 } else { hex(at) };
            let found = e.symbols.iter().find(|s| s.name == n && s.address == at && s.size == hex(size));
            let found = found.unwrap_or_else(|| panic!("{name}: {line}"));
            assert_eq!(found.binding == Binding::Local, kind.chars().all(|c| c.is_ascii_lowercase()), "{name}: {line}");
            seen += 1;
        }
        assert_eq!(e.symbols.iter().filter(|s| s.size > 0).count(), seen, "{name}");
        assert!(seen >= 12, "{name}: {seen}");
    }
}

#[test]
fn places_of_storage_are_those_of_readelf() {
    for name in ALL {
        let e = elf(name);
        let said: Vec<Segment> = text(&format!("{name}.segments"))
            .lines()
            .filter_map(|l| l.trim().strip_prefix("LOAD"))
            .map(|l| l.split_whitespace().take(5).map(hex).collect::<Vec<_>>())
            .map(|n| Segment { offset: n[0], address: n[1], load: n[2], stored: n[3], size: n[4] })
            .collect();
        assert_eq!(e.segments, said, "{name}");
        // And the map of the same linker has it section by section.
        for o in map(name).sections.iter().filter(|o| o.size > 0) {
            let s = e.sections.iter().find(|s| s.name == o.name).unwrap();
            if s.flash {
                assert_eq!(s.load, o.load.unwrap_or(o.address), "{name} {}", o.name);
            }
        }
        let fast = e.sections.iter().find(|s| s.name == ".fast").unwrap();
        assert!(fast.flash && fast.ram && fast.address == 0x2000_0000 && fast.load > 0x0800_0000, "{name} {fast:?}");
    }
}

#[test]
fn memories_are_as_full_as_the_linker_says() {
    for name in ["gnu-i386-v1", "gnu-i386-v2", "gnu-x64-v1"] {
        let m = map(name);
        assert_eq!(m.linker, Linker::Gnu);
        let (full, outside) = region_use(&elf(name), &m.regions);
        assert_eq!(outside, Vec::<String>::new());
        let mut seen = 0;
        for line in text(&format!("{name}.usage")).lines().skip(1) {
            let w: Vec<&str> = line.split_whitespace().collect();
            let r = full.iter().find(|r| w[0] == format!("{}:", r.region.name)).unwrap();
            let unit = |u: &str| if u == "KB" { 1024 } else { 1 };
            assert_eq!(r.reach, w[1].parse::<u64>().unwrap() * unit(w[2]), "{name}: {line}");
            assert_eq!(r.region.length, w[3].parse::<u64>().unwrap() * unit(w[4]), "{name}: {line}");
            assert_eq!(format!("{:.2}%", r.percent().unwrap()), w[5], "{name}: {line}");
            assert!(r.used <= r.reach && r.over == 0);
            seen += 1;
        }
        assert_eq!(seen, 2);
    }
}

#[test]
fn every_byte_of_the_map_is_at_a_file() {
    for name in ALL {
        let (e, m) = (elf(name), map(name));
        let f = by_file(&e, &m);
        assert_eq!(f.notes, Vec::<String>::new(), "{name}");
        let add = |a: Use, b: Use| Use {
            code: a.code + b.code,
            constant: a.constant + b.constant,
            data: a.data + b.data,
            zero: a.zero + b.zero,
            flash: a.flash + b.flash,
            ram: a.ram + b.ram,
        };
        assert_eq!(f.files.iter().fold(f.rest, |a, x| add(a, x.bytes)), total(&e), "{name}");
        // The linker script keeps 1024 bytes for the stack, and they belong to nobody.
        assert!(f.rest.zero >= 1024 && f.rest.zero < 1100, "{name} {:?}", f.rest);

        // One compiled file by hand: checksum.c has one function that is used, and nothing else.
        let checksum = e.symbols.iter().find(|s| s.name == "checksum").unwrap().size;
        let x = f.files.iter().find(|x| x.name.ends_with("libutil.a(checksum.o)")).unwrap();
        assert!(x.library().unwrap().ends_with("libutil.a"));
        if name != "lld-mips-v1" {
            assert_eq!(x.bytes, Use { code: checksum, flash: checksum, ..Use::default() }, "{name}");
        }
        // main.c: a counter, the shared word, and what is copied into RAM: the function in .fast and `interval`.
        let x = f.files.iter().find(|x| x.name.ends_with("/main.o")).unwrap().bytes;
        assert_eq!((x.zero, x.data), (8, 4), "{name}");
        assert!(x.ram > 12 && x.flash == x.code + x.constant + x.data, "{name} {x:?}");
    }
}

#[test]
fn a_map_alone_comes_to_the_same() {
    for name in ["gnu-i386-v1", "gnu-i386-v2", "gnu-x64-v1", "lld-arm-v1", "lld-arm-v2"] {
        let (known, guessed) = (by_file(&elf(name), &map(name)), files_of_map(&map(name)));
        assert!(guessed.guessed && !known.guessed);
        let sizes = |f: &Files| {
            let mut v: Vec<_> = f.files.iter().map(|x| (x.name.clone(), x.bytes.flash, x.bytes.ram)).collect();
            v.sort();
            v
        };
        assert_eq!(sizes(&known), sizes(&guessed), "{name}");
    }
}

#[test]
fn a_map_of_another_build_is_noticed() {
    let f = by_file(&elf("gnu-i386-v1"), &map("gnu-i386-v2"));
    assert!(f.notes[0].contains("does not fit"), "{:?}", f.notes);
}

#[test]
fn two_builds() {
    for (a, b) in [("gnu-i386-v1", "gnu-i386-v2"), ("lld-arm-v1", "lld-arm-v2")] {
        let (old, new) = (elf(a), elf(b));
        let d = compare(&old, &new);
        assert_eq!((d.before, d.after), (total(&old), total(&new)));
        let of = |n: &str| d.symbols.iter().find(|c| c.name == n).unwrap_or_else(|| panic!("{b}: {n}"));
        // sensor.c: 16 readings of 4 bytes become 64, one function and one pointer go, one byte comes.
        let r = of("readings");
        assert_eq!((r.before, r.after, r.delta(), r.file.as_deref()), (Some(64), Some(256), 192, Some("sensor.c")));
        assert_eq!((of("sensor_hook").before, of("sensor_hook").after), (Some(4), None));
        assert_eq!((of("sensor_mode").before, of("sensor_mode").after), (None, Some(1)));
        assert!(of("sensor_old").after.is_none());
        assert_eq!(d.symbols[0].name, "readings");
        assert!(d.symbols.iter().all(|c| c.name != "checksum" && c.name != "count"));
        for s in &d.sections {
            let size = |e: &Elf| e.sections.iter().find(|x| x.name == s.name).map(|x| x.size);
            assert_eq!((s.before, s.after), (size(&old), size(&new)));
        }

        // The compiled files lie in another folder, and are still told to be the same.
        let files = compare_files(&by_file(&old, &map(a)), &by_file(&new, &map(b)));
        let sensor = files.iter().find(|f| f.name.ends_with("/sensor.o")).unwrap();
        assert!(sensor.before.is_some() && sensor.delta().1 >= 189, "{sensor:?}");
        assert!(files.iter().all(|f| !f.name.contains("checksum")), "{files:?}");

        assert!(compare(&old, &old).symbols.is_empty() && compare(&old, &old).sections.is_empty());
    }
}

#[test]
fn stacks_of_gcc_and_clang() {
    let s = Stacks::read(&text("gnu-i386-v1.su"));
    assert!(s.notes.is_empty());
    assert_eq!(s.frames.len(), 10);
    assert!(s.frames.is_sorted_by(|a, b| a.bytes >= b.bytes));
    let of = |s: &Stacks, n: &str| s.frames.iter().find(|f| f.function == n).unwrap().clone();
    let a = of(&s, "average");
    assert_eq!((a.path.as_str(), a.line, a.growth), ("average.c", Some(2), Growth::Unbounded));
    assert_eq!(of(&s, "checksum").growth, Growth::Fixed);
    assert_eq!(of(&s, "start").growth, Growth::Bounded);
    // clang leaves the column out.
    let c = Stacks::read(&text("lld-arm-v1.su"));
    assert_eq!((c.frames.len(), of(&c, "average").line), (10, Some(2)));

    // The frame that `start` sends grew from 24 to 56 bytes, so its stack grew by 32.
    let d = compare_stacks(&c, &Stacks::read(&text("lld-arm-v2.su")));
    let start = d.iter().find(|c| c.name == "start").unwrap();
    assert_eq!((start.delta(), start.file.as_deref()), (32, Some("main.c")));
}

#[test]
fn padding_has_no_name() {
    for name in ALL {
        let e = elf(name);
        let at = |n: &str| e.sections.iter().position(|s| s.name == n).unwrap();
        let free = e.unnamed();
        // The stack of the linker script has no symbol. `start` and the others fill .boot.
        assert_eq!(free[at(".stack")], e.sections[at(".stack")].size, "{name}");
        assert_eq!(free[at(".boot")], 0, "{name}");
    }
}

/// Numbers that look random and are the same in each run (xorshift64, Marsaglia 2003).
struct Dice(u64);
impl Dice {
    fn roll(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }
}

fn use_all(e: &Elf, m: &Map) {
    let _ = (total(e), berkeley(e), e.unnamed(), e.pieces().len(), region_use(e, &m.regions));
    let f = by_file(e, m);
    let _ = (compare(e, e), compare_files(&f, &files_of_map(m)));
}

#[test]
fn damaged_programs_never_stop_it() {
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let mut read = 0;
    for name in ALL {
        let good = std::fs::read(path(&format!("{name}.elf"))).unwrap();
        let m = map(name);
        for end in (0..good.len()).step_by(7) {
            if let Ok(e) = Elf::read(&good[..end]) {
                use_all(&e, &m);
            }
        }
        let tables = good.len() * 2 / 3;
        for round in 0..3000 {
            let mut bad = good.clone();
            for _ in 0..=dice.roll(6) {
                // The header and the tables at the end are where it hurts.
                let at = match round % 3 {
                    0 => dice.roll(64),
                    1 => tables + dice.roll(good.len() - tables),
                    _ => dice.roll(good.len()),
                };
                bad[at] = [0, 1, 0x7f, 0x80, 0xff, dice.roll(256) as u8][dice.roll(6)];
            }
            if let Ok(e) = Elf::read(&bad) {
                use_all(&e, &m);
                read += 1;
            }
        }
    }
    assert!(read > 1000, "{read}");
}

#[test]
fn damaged_texts_never_stop_it() {
    let mut dice = Dice(88_172_645_463_325_252);
    for name in ALL {
        let e = elf(name);
        for (good, is_map) in [(text(&format!("{name}.map")), true), (text(&format!("{name}.su")), false)] {
            for _ in 0..500 {
                let mut bad = good.clone().into_bytes();
                for _ in 0..=dice.roll(20) {
                    let at = dice.roll(bad.len());
                    bad[at] = b"\n\t :()0fx.\xc3\xff-="[dice.roll(14)];
                }
                bad.truncate(1 + dice.roll(bad.len()));
                let bad = String::from_utf8_lossy(&bad);
                if !is_map {
                    let s = Stacks::read(&bad);
                    let _ = compare_stacks(&s, &s);
                } else if let Ok(m) = Map::read(&bad) {
                    use_all(&e, &m);
                }
            }
        }
    }
}

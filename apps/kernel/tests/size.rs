//! Where the flash and RAM went: the builds in crates/elf-size/tests/data (GCC with GNU ld, and clang with lld), put
//! where PlatformIO and Zephyr leave theirs. The numbers are held against what `size` and `ld --print-memory-usage` said.

use std::path::{Path, PathBuf};

use kernel::size::{self, bytes, change, grew};
use kernel::upload::Tool;

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/elf-size/tests/data").join(name)
}

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Place {
        let d = std::env::temp_dir().join(format!("kernel-size-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Place(d)
    }

    fn put(&self, from: &str, to: &str) {
        let p = self.0.join(to);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::copy(data(from), p).unwrap();
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// text, data and bss from the .size file that `size` wrote.
fn said(name: &str) -> Vec<u64> {
    std::fs::read_to_string(data(&format!("{name}.size"))).unwrap().lines().nth(1).unwrap().split_whitespace().take(3).map(|n| n.parse().unwrap()).collect()
}

#[test]
fn a_platformio_build_with_a_map_is_read_as_size_and_ld_say() {
    let p = Place::new("gnu");
    p.put("gnu-i386-v1.elf", ".pio/build/uno/firmware.elf");
    p.put("gnu-i386-v1.map", ".pio/build/uno/firmware.map");
    p.put("gnu-i386-v1.su", ".pio/build/uno/src/main.su");
    let s = size::read(Tool::PlatformIo, &p.0).unwrap();
    let n = said("gnu-i386-v1");
    assert_eq!((s.berkeley.text, s.berkeley.data, s.berkeley.bss), (n[0], n[1], n[2]));
    // ld --print-memory-usage: FLASH 507 B of 64 KB, RAM 1344 B of 8 KB.
    let r: Vec<(&str, u64, u64)> = s.regions.iter().map(|r| (r.region.name.as_str(), r.reach, r.region.length)).collect();
    assert_eq!(r, [("FLASH", 507, 64 << 10), ("RAM", 1344, 8 << 10)]);
    let files = s.files.as_ref().expect("bytes per file from the map");
    assert!(files.files.iter().any(|f| f.name.ends_with("main.o")), "{:?}", files.files);
    assert!(s.stacks.as_ref().is_some_and(|st| st.frames.iter().any(|f| f.function == "spin" && f.bytes == 24)));
    assert!(!s.in_flash.is_empty() && !s.in_ram.is_empty());
    assert!(s.not_counted.iter().all(|w| !w.contains("map file")), "{:?}", s.not_counted);
    assert!(s.not_counted.iter().any(|w| w.starts_with("The heap")));
}

#[test]
fn without_a_map_it_says_what_is_not_counted() {
    let p = Place::new("lld");
    p.put("lld-arm-v1.elf", "build/zephyr/zephyr.elf");
    let s = size::read(Tool::West, &p.0).unwrap();
    let n = said("lld-arm-v1");
    assert_eq!((s.berkeley.text, s.berkeley.data, s.berkeley.bss), (n[0], n[1], n[2]));
    assert!(s.files.is_none() && s.regions.is_empty());
    assert!(s.not_counted.iter().any(|w| w.contains("no map file beside zephyr.elf")), "{:?}", s.not_counted);
    assert!(s.not_counted.iter().any(|w| w.contains("-fstack-usage")));
    assert!(s.total.flash > 0, "flash is counted from the ELF alone");
}

#[test]
fn a_map_of_lld_names_no_memories_and_says_so() {
    let p = Place::new("lld-map");
    p.put("lld-arm-v1.elf", "build/zephyr/zephyr.elf");
    p.put("lld-arm-v1.map", "build/zephyr/zephyr.map");
    let s = size::read(Tool::West, &p.0).unwrap();
    assert!(s.files.is_some());
    assert!(s.not_counted.iter().any(|w| w.contains("does not name its memories")), "{:?}", s.not_counted);
}

#[test]
fn the_next_build_names_what_grew() {
    let p = Place::new("two");
    p.put("gnu-i386-v1.elf", ".pio/build/uno/firmware.elf");
    p.put("gnu-i386-v1.map", ".pio/build/uno/firmware.map");
    let before = size::read(Tool::PlatformIo, &p.0).unwrap();
    p.put("gnu-i386-v2.elf", ".pio/build/uno/firmware.elf");
    p.put("gnu-i386-v2.map", ".pio/build/uno/firmware.map");
    let after = size::read(Tool::PlatformIo, &p.0).unwrap();
    let g = grew(&before, &after);
    assert_eq!(g.flash, i128::from(after.total.flash) - i128::from(before.total.flash));
    assert!(!g.files.is_empty(), "the files that changed are named");
    assert!(g.files.iter().all(|f| f.1 != 0 || f.2 != 0));
    assert!(!g.symbols.is_empty());
    assert!(g.notes.is_empty());
}

#[test]
fn a_variable_that_begins_with_a_value_is_in_the_ram_list_too() {
    let s = size::read_files(&data("gnu-i386-v1.elf"), None, None, "").unwrap();
    // From nm -S: outgoing B 0x80, readings b 0x40, spin T 0x20 (code that runs in RAM), then 4 bytes each for count
    // (two of them), interval D, sensor_hook D and shared_word B. interval, sensor_hook and spin take flash too.
    let ram: Vec<(&str, u64)> = s.in_ram.iter().map(|(n, b)| (n.as_str(), *b)).collect();
    assert_eq!(ram, [("outgoing", 128), ("readings", 64), ("spin", 32), ("count", 4), ("count", 4), ("interval", 4), ("sensor_hook", 4), ("shared_word", 4)]);
    // The list of flash stops at its twelve largest, so the 4-byte ones are not in it. spin is.
    assert!(s.in_flash.iter().any(|p| p.0 == "spin"), "{:?}", s.in_flash);
}

#[test]
fn no_build_is_said() {
    let p = Place::new("none");
    assert!(size::read(Tool::PlatformIo, &p.0).unwrap_err().contains("no build yet"));
}

#[test]
fn sizes_are_written_as_people_read_them() {
    assert_eq!((bytes(512), bytes(2048), bytes(1_572_864)), ("512 B".into(), "2.0 KB".into(), "1.50 MB".into()));
    assert_eq!((change(-40), change(1300)), ("-40 B".into(), "+1.3 KB".into()));
}

#[test]
fn each_memory_that_grew_is_named_as_ld_said_it() {
    let p = Place::new("regions");
    p.put("gnu-i386-v1.elf", ".pio/build/uno/firmware.elf");
    p.put("gnu-i386-v1.map", ".pio/build/uno/firmware.map");
    let before = size::read(Tool::PlatformIo, &p.0).unwrap();
    p.put("gnu-i386-v2.elf", ".pio/build/uno/firmware.elf");
    p.put("gnu-i386-v2.map", ".pio/build/uno/firmware.map");
    let after = size::read(Tool::PlatformIo, &p.0).unwrap();
    // ld --print-memory-usage: FLASH 507 B -> 475 B, RAM 1344 B -> 1536 B.
    assert_eq!(grew(&before, &after).regions, [("FLASH".to_string(), -32), ("RAM".to_string(), 192)]);
    assert_eq!(grew(&after, &before).regions, [("FLASH".to_string(), 32), ("RAM".to_string(), -192)]);
    assert_eq!(grew(&after, &after).regions, [("FLASH".to_string(), 0), ("RAM".to_string(), 0)]);
}

#[test]
fn a_build_without_a_map_has_no_memories_to_compare_and_says_not_by_file() {
    let p = Place::new("nomap-grew");
    p.put("gnu-i386-v1.elf", "a/firmware.elf");
    p.put("gnu-i386-v1.map", "a/firmware.map");
    p.put("gnu-i386-v2.elf", "b/firmware.elf");
    let with = size::read_files(&p.0.join("a/firmware.elf"), Some(&p.0.join("a/firmware.map")), None, "").unwrap();
    let without = size::read_files(&p.0.join("b/firmware.elf"), None, None, "").unwrap();
    let g = grew(&with, &without);
    assert!(g.regions.is_empty(), "a memory is compared only when both maps name it");
    assert!(g.notes.iter().any(|n| n.contains("no map")), "{:?}", g.notes);
    assert_eq!(g.ram, i128::from(without.total.ram) - i128::from(with.total.ram), "the totals still come from the two ELFs");
}

#[test]
fn a_memory_that_does_not_fit_is_said_in_bytes_and_never_as_a_share() {
    assert_eq!(size::region_line(475, 64 << 10, 0), "475 B of 64.0 KB (0.7%)");
    assert_eq!(size::region_line(9000, 8 << 10, 808), "8.8 KB of 8.0 KB: 808 B too much");
    assert_eq!(size::region_line(0, 0, 0), "0 B of 0 B (0.0%)", "no length is not a crash");
    assert_eq!(size::short_file(".pio/build/uno/src/main.cpp.o"), "src/main.cpp.o");
    assert_eq!(size::short_file("main.o"), "main.o");
}

#[test]
fn the_report_says_each_memory_the_growth_and_what_is_not_counted() {
    let p = Place::new("report");
    p.put("gnu-i386-v1.elf", "a/firmware.elf");
    p.put("gnu-i386-v1.map", "a/firmware.map");
    p.put("gnu-i386-v2.elf", "b/firmware.elf");
    p.put("gnu-i386-v2.map", "b/firmware.map");
    let a = size::read_files(&p.0.join("a/firmware.elf"), Some(&p.0.join("a/firmware.map")), None, "").unwrap();
    let b = size::read_files(&p.0.join("b/firmware.elf"), Some(&p.0.join("b/firmware.map")), None, "").unwrap();
    let r = size::report(&b, Some(&grew(&a, &b)));
    assert!(r.contains("FLASH: 475 B of 64.0 KB (0.7%)\nRAM: 1.5 KB of 8.0 KB (18.8%)\n"), "{r}");
    assert!(r.contains("FLASH: -32 B") && r.contains("RAM: +192 B"), "{r}");
    assert!(r.contains("Not counted:") && r.contains("The heap"), "{r}");
    let alone = size::report(&a, None);
    assert!(alone.contains("no build before to compare with") && alone.contains("RAM: 1.3 KB of 8.0 KB (16.4%)"), "{alone}");
    // No map: the totals, and that the chip's size is not known, never zero.
    let bare = size::read_files(&p.0.join("a/firmware.elf"), None, None, "link with -Wl,-Map=<name>.map").unwrap();
    let t = size::report(&bare, None);
    assert!(t.contains("the chip's size is not known") && !t.contains("FLASH:"), "{t}");
}

/// Two environments of one project are two boards. Building one after the other is no growth.
#[test]
fn a_build_of_another_environment_is_not_the_build_before() {
    use std::sync::Arc;
    let p = Place::new("two-boards");
    let read = |from: &str, to: &str| {
        p.put(from, to);
        Arc::new(size::read_files(&p.0.join(to), None, None, "").unwrap())
    };
    let uno = read("gnu-i386-v1.elf", ".pio/build/uno/firmware.elf");
    let nano = read("gnu-i386-v2.elf", ".pio/build/nano33/firmware.elf");
    assert!(size::build_before(None, None, &uno).is_none(), "the first build has none before it");
    assert!(size::build_before(Some(&uno), None, &nano).is_none(), "another board");
    // The same environment, built again with other code, and then read again with nothing new.
    let again = read("gnu-i386-v2.elf", ".pio/build/uno/firmware.elf");
    let before = size::build_before(Some(&uno), None, &again).expect("the build before");
    assert!(Arc::ptr_eq(&before, &uno));
    assert!(Arc::ptr_eq(&size::build_before(Some(&again), Some(&before), &again).unwrap(), &uno));
    assert_eq!(size::build_name(&nano.elf), "nano33/firmware.elf");
}

/// The map of the build before stands beside a new ELF: its numbers by file are not this program's, and that is said.
#[test]
fn a_map_of_another_build_is_said_beside_the_sizes_by_file() {
    let read = |elf: &str, map: &str| size::read_files(&data(elf), Some(&data(map)), None, "").unwrap();
    let old_map = read("gnu-i386-v2.elf", "gnu-i386-v1.map");
    assert!(old_map.not_counted.iter().any(|w| w.starts_with("By source file, not checked: This map does not fit this program")), "{:?}", old_map.not_counted);
    let own = read("gnu-i386-v1.elf", "gnu-i386-v1.map");
    assert!(own.not_counted.iter().all(|w| !w.contains("not checked")), "{:?}", own.not_counted);
    let g = grew(&own, &old_map);
    assert!(g.files.is_empty() && g.notes.iter().any(|n| n.contains("does not fit")), "{g:?}");
    assert!(size::report(&old_map, Some(&g)).contains("does not fit this program"));
}

/// The map with its RAM taken away: .data and .bss lie in no memory that it names, and that is said with their sizes.
#[test]
fn sections_outside_of_the_memories_of_the_map_are_named() {
    let p = Place::new("outside");
    let map = std::fs::read_to_string(data("gnu-i386-v1.map")).unwrap();
    let less: String = map.lines().filter(|l| !(l.starts_with("RAM ") && l.contains("0x"))).map(|l| format!("{l}\n")).collect();
    assert_ne!(less.lines().count(), map.lines().count(), "the line of the RAM is taken away");
    std::fs::write(p.0.join("less.map"), less).unwrap();
    let s = size::read_files(&data("gnu-i386-v1.elf"), Some(&p.0.join("less.map")), None, "").unwrap();
    assert_eq!(s.regions.len(), 1);
    let bss = s.section(".bss").unwrap();
    let said = s.not_counted.iter().find(|w| w.starts_with("In none of the memories")).unwrap_or_else(|| panic!("{:?}", s.not_counted));
    assert!(said.contains(&format!(".bss {bss} B")), "{said}");
    let whole = size::read_files(&data("gnu-i386-v1.elf"), Some(&data("gnu-i386-v1.map")), None, "").unwrap();
    assert!(whole.not_counted.iter().all(|w| !w.starts_with("In none")), "{:?}", whole.not_counted);
}

/// The window watches these files, so none that the answer is read from may be missing. One that is not there yet is named too.
#[test]
fn the_files_behind_the_size_are_named() {
    let root = Path::new("/p");
    let elf = root.join(".pio/build/uno/firmware.elf");
    let of = |names: &[&str]| names.iter().map(|n| root.join(n)).collect::<Vec<_>>();
    assert_eq!(size::behind(root, Some(&elf)), of(&[".pio/build/uno/firmware.elf", ".pio/build/uno/firmware.map", ".pio/build/uno/firmware.elf.map", "release-gate.txt", "size-budget.txt", "stack-budget.txt"]));
    assert_eq!(size::behind(root, None), of(&["release-gate.txt", "size-budget.txt", "stack-budget.txt"]));
    // The map that is watched is the one that is read.
    let p = Place::new("behind");
    p.put("gnu-i386-v1.elf", ".pio/build/uno/firmware.elf");
    p.put("gnu-i386-v1.map", ".pio/build/uno/firmware.map");
    let elf = p.0.join(".pio/build/uno/firmware.elf");
    let s = size::read_build(Tool::PlatformIo, &elf).unwrap();
    assert!(s.elf == elf && s.map.as_ref().is_some_and(|m| size::behind(&p.0, Some(&elf)).contains(m)), "{:?}", s.map);
    assert_eq!(size::read(Tool::PlatformIo, &p.0).unwrap().berkeley, s.berkeley);
}

/// The Pico SDK writes blink.elf.map beside blink.elf. Without it the memories have no names, and no share can be checked.
#[test]
fn the_map_that_the_pico_sdk_writes_is_found() {
    let p = Place::new("pico");
    p.put("gnu-i386-v1.elf", "build/blink.elf");
    p.put("gnu-i386-v1.map", "build/blink.elf.map");
    let s = size::read(Tool::Pico, &p.0).unwrap();
    let map = p.0.join("build/blink.elf.map");
    assert_eq!((s.map.as_ref(), s.regions.len()), (Some(&map), 2));
    assert!(size::behind(&p.0, Some(&s.elf)).contains(&map));
    // A program without an ending has one name for its map, and it is watched once.
    assert_eq!(size::behind(&p.0, Some(&p.0.join("app"))).iter().filter(|f| f.ends_with("app.map")).count(), 1);
}

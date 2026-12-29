//! A project with the presets that STM32CubeMX writes, and a small ELF, both made here byte by byte. No compiler and no CMake
//! is needed. The tests of `kernel-cli` use this file too.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const ARM: u16 = 40;
pub const X86_64: u16 = 62;

pub const PRESETS: &str = r#"{"version":3,"configurePresets":[{"name":"default","hidden":true,"generator":"Ninja","binaryDir":"${sourceDir}/build/${presetName}","toolchainFile":"${sourceDir}/cmake/gcc-arm-none-eabi.cmake"},{"name":"Debug","inherits":"default"},{"name":"Release","inherits":"default"}]}"#;

/// The program of `const int table[1000]; int x = 7; char buf[2048];` as an ELF of 32 bits: .rodata has 1000 x 4 = 4,000 bytes,
/// .data 4 and .bss 2,048. `kind` is 2 for a program and 1 for an object file.
pub fn elf(machine: u16, kind: u16) -> Vec<u8> {
    let names = b"\0.rodata\0.data\0.bss\0.shstrtab\0";
    let (rodata_at, data_at) = (52u32, 52 + 4000u32);
    let names_at = data_at + 4;
    let table_at = names_at + names.len() as u32 + 2;
    let mut out = b"\x7fELF\x01\x01\x01".to_vec();
    out.resize(16, 0);
    out.extend(kind.to_le_bytes());
    out.extend(machine.to_le_bytes());
    // Version, entry, no table of segments, the table of sections, flags.
    for n in [1u32, 0x0800_0000, 0, table_at, 0] {
        out.extend(n.to_le_bytes());
    }
    // The sizes of the header and of an entry in each table, how many there are, and which one has the names.
    for n in [52u16, 32, 0, 40, 5, 4] {
        out.extend(n.to_le_bytes());
    }
    out.resize(data_at as usize, 0x55);
    out.extend(7u32.to_le_bytes());
    out.extend(names);
    out.resize(table_at as usize, 0);
    // Name, type, flags, address, offset, size, link, info, align, entry size.
    let sections: [[u32; 10]; 5] = [
        [0; 10],
        [1, 1, 2, 0x0800_0000, rodata_at, 4000, 0, 0, 4, 0],
        [9, 1, 3, 0x2000_0000, data_at, 4, 0, 0, 4, 0],
        [15, 8, 3, 0x2000_0004, names_at, 2048, 0, 0, 4, 0],
        [20, 3, 0, 0, names_at, names.len() as u32, 0, 0, 1, 0],
    ];
    for n in sections.iter().flatten() {
        out.extend(n.to_le_bytes());
    }
    out
}

/// The same program with debug information that names one source, and the folder that the compiler ran in.
pub fn elf_of(folder: &Path, source: &Path) -> Vec<u8> {
    let mut out = elf(ARM, 2);
    let word = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) as usize;
    // Where the table of sections is, and its 5 entries of 40 bytes.
    let table_at = word(&out, 32);
    let mut table = out[table_at..table_at + 200].to_vec();
    // The names of the new sections begin at 30 and at 30 + 12 = 42.
    let names = b"\0.rodata\0.data\0.bss\0.shstrtab\0.debug_info\0.debug_abbrev\0";
    // DWARF 4 with addresses of 4 bytes: one unit, of kind 1, with its name and its folder.
    let mut unit = vec![4, 0, 0, 0, 0, 0, 4, 1];
    for text in [source, folder] {
        unit.extend(text.to_str().unwrap().bytes().chain([0]));
    }
    let info = [&(unit.len() as u32).to_le_bytes()[..], &unit].concat();
    // Kind 1 is a compile unit (0x11) without children: a name (0x03) and a folder (0x1b), each as a text (0x08).
    let kinds = [1, 0x11, 0, 0x03, 0x08, 0x1b, 0x08, 0, 0, 0];
    let mut add = |bytes: &[u8]| {
        let at = out.len() as u32;
        out.extend(bytes);
        out.resize(out.len().next_multiple_of(4), 0);
        at
    };
    let (names_at, info_at, kinds_at) = (add(names), add(&info), add(&kinds));
    // The section with the names is entry 4: its offset is the field at 16, and its size the one at 20.
    table[176..180].copy_from_slice(&names_at.to_le_bytes());
    table[180..184].copy_from_slice(&(names.len() as u32).to_le_bytes());
    for row in [[30, 1, 0, 0, info_at, info.len() as u32, 0, 0, 1, 0], [42, 1, 0, 0, kinds_at, kinds.len() as u32, 0, 0, 1, 0]] {
        table.extend(row.iter().flat_map(|n: &u32| n.to_le_bytes()));
    }
    let table_at = add(&table);
    out[32..36].copy_from_slice(&table_at.to_le_bytes());
    out[48..50].copy_from_slice(&7u16.to_le_bytes());
    out
}

pub struct Project {
    /// The test's own folder. The settings are in it too, beside the project.
    pub top: PathBuf,
    pub root: PathBuf,
}

impl Project {
    pub fn new(name: &str) -> Project {
        let top = std::env::temp_dir().join(format!("kernel-presets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(top.join("fw")).unwrap();
        let top = kernel::place::real(&top).unwrap();
        let p = Project { root: top.join("fw"), top };
        p.write("CMakeLists.txt", b"project(fw C ASM)\nadd_executable(fw Core/Src/main.c)\n");
        p.write("CMakePresets.json", PRESETS.as_bytes());
        p.write("Core/Src/main.c", b"const int table[1000];\nint x = 7;\nchar buf[2048];\n");
        p.write("Core/Inc/main.h", b"extern int x;\n");
        p.write("release-gate.txt", b"section .rodata present\n");
        p
    }

    /// Writes a file and makes it one hour old, so that what a test makes newer is newer on every file system.
    pub fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let at = self.root.join(name);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, bytes).unwrap();
        self.newer(&at, 0);
        at
    }

    /// Sets the time of a file: `seconds` after the one that every file here has.
    pub fn newer(&self, at: &Path, seconds: u64) {
        static NOW: std::sync::OnceLock<SystemTime> = std::sync::OnceLock::new();
        let old = *NOW.get_or_init(SystemTime::now) - Duration::from_secs(3600);
        std::fs::File::options().write(true).open(at).unwrap().set_modified(old + Duration::from_secs(seconds)).unwrap();
    }

    /// The file that Kernel's window keeps its choices in, in a settings folder of this test.
    pub fn store(&self) -> PathBuf {
        let base = if cfg!(target_os = "macos") { "Library/Application Support" } else { "" };
        self.top.join("home").join(base).join("Quarter/Kernel").join(kernel::cmake_build::FILE)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

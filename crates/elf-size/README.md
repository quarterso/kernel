# quarter-elf-size

Where the memory of a firmware goes. It reads the program (ELF), the map that the linker wrote, and the stack files of
the compiler, and tells what changed between two builds. A library with no window code and no other crates. No app uses
it yet.

## Use

```rust,no_run
use std::path::Path;
use quarter_elf_size::{Elf, Map, Stacks, by_file, compare, region_use, total};

fn tour() -> Result<(), String> {
    let elf = Elf::open(Path::new("firmware.elf"))?;
    let all = total(&elf);
    println!("flash {} B, RAM {} B", all.flash, all.ram);
    for s in elf.pieces() { println!("{} B {}", s.size, s.name); }        // every named piece of memory once

    let map = Map::open(Path::new("firmware.map"))?;
    for f in by_file(&elf, &map).files { println!("{} B {}", f.bytes.flash, f.name); }
    for r in region_use(&elf, &map.regions).0 { println!("{} of {} B {}", r.reach, r.region.length, r.region.name); }

    let old = Elf::open(Path::new("old.elf"))?;
    for c in compare(&old, &elf).symbols { println!("{:+} B {}", c.delta(), c.name); }

    for f in Stacks::folder(Path::new("build"))?.frames { println!("{} B {}", f.bytes, f.function); }
    Ok(())
}
```

Or look at a firmware of yours:

```sh
cargo run -p quarter-elf-size --example look -- new.elf --map new.map --su build --against old.elf --against-map old.map
```

The files come from flags of the build: `-Wl,-Map=firmware.map` for the map, `-fstack-usage` for the stack, and
`-ffunction-sections -fdata-sections` so that the map has each function by itself. For Rust the map is
`-C link-arg=-Map=firmware.map`.

## What the numbers mean

All are bytes.

| Number | What it is |
|---|---|
| `flash` | Sections that are loaded and have bytes in the file. The same as text + data of `size` in the usual firmware. |
| `ram` | Sections that are zeroed, and those that are stored at one address and run at another, because something copies them. A function in RAM is in both numbers. Overlays that share an address are added up, and so are thread-local zeros; `RegionUse` counts shared addresses once. |
| `Berkeley` | text, data and bss by the rule of GNU `size`. |
| `RegionUse::reach` | From the beginning of a memory to the end of the last section, gaps included. This is "Used Size" of `ld --print-memory-usage`. `used` is the same without the gaps. |
| `FileUse::bytes` | What one compiled file gave. All files and `rest` (padding, room that the linker script keeps) add up to the whole program. |
| `Frame::bytes` | The stack of one function alone, without those that it calls. |

If a program copies nothing at its start, its writable data counts as RAM and as flash, as it does for `size`. The
lists of start functions (`.init_array`) are only read, so they are RAM only when they are copied.

## How it was checked

- `tests/data` has six small programs, built by `make.sh` there with GCC 15.2 and GNU ld 2.46 (x86, 32 and 64 bits) and
  with clang 21 and LLVM lld (Arm Cortex-M4, and MIPS for the other byte order). Sections, symbols, sums, places of
  storage and the fill of the memories are equal to what `size`, `nm -S`, `readelf -l` and `ld --print-memory-usage` say.
- Files made by hand in `tests/made.rs`, for all four forms of ELF, with sums that can be done on paper.
- 18 000 programs and 6 000 texts with damaged bytes, and programs cut off at every seventh byte: no panic.
- The library of the Rust compiler, 137 MB of loaded sections with 110 116 symbols, was read and sorted in 1.3 s on the test computer. This
  was done once by hand.

## What does not work, or is not here

- **Not tried on a real product's firmware.** The Arm programs come from clang and lld. A map of `arm-none-eabi-gcc` has
  the form of GNU ld, which is tested with x86 programs only.
- The maps of Keil (armlink), IAR and Apple's ld are refused. So is a GNU map in another language: link with `LC_ALL=C`.
- **Bytes per file need the map.** They are not worked out from debug information. Headers and inlined functions count
  for the compiled file that they ended up in.
- `flash` is everything with bytes in the file, so the EEPROM and the fuses of an AVR program are in it too. Give their
  memories as regions to tell them apart.
- With link-time optimisation the map names the temporary files of the linker, so the files mean little and do not match
  between two builds.
- lld does not write the memories of the chip into its map. Give them by hand (`Region::parse("RAM=0x20000000+128K")`).
  Linker scripts are not read.
- lld joins texts and constants of several files and books them under `<internal>`.
- The stack is for each function alone. The deepest chain of calls, interrupts, and functions from libraries without
  `.su` files are not known, so it does not say how large the stack has to be. The compiler also lists functions that the
  linker threw away later.
- `compare` looks at sizes. Code that changed and kept its size is not seen.
- C++ and Rust names are shown as the linker has them. The hash in the older Rust names is left out when two builds are
  matched; nothing is left out of the newer names (`_R...`).
- A map without its program: what a section is for is guessed by its name, and `Files::guessed` says so.

## Limits

Programs up to 512 MiB, maps up to 256 MiB, 200 000 sections, 8 million symbols or pieces of a map, 128 MiB of names.
Stack files up to 16 MiB each and 256 MiB together, with 500 000 functions; links in the folder are not followed, and it goes 32 folders deep. Beyond a limit it
refuses, or leaves something out and says so in `notes`. Names longer than 4096 bytes are cut.

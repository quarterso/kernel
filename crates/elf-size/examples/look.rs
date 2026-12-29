//! Prints where the memory of a firmware goes, and what changed since another build.
//!   cargo run -p quarter-elf-size --example look -- firmware.elf
//!   cargo run -p quarter-elf-size --example look -- new.elf --map new.map --su build --against old.elf --against-map old.map
//!   ... --region FLASH=0x08000000+512K --region RAM=0x20000000+128K   (when the map does not name the memories)

use std::path::PathBuf;

use quarter_elf_size::{
    Change, Class, Elf, Growth, Map, Region, Stacks, by_file, compare, compare_files, compare_stacks, region_use, total,
};

const MOST: usize = 20;

#[derive(Default)]
struct Asked {
    program: Option<PathBuf>,
    map: Option<PathBuf>,
    su: Option<PathBuf>,
    against: Option<PathBuf>,
    against_map: Option<PathBuf>,
    against_su: Option<PathBuf>,
    regions: Vec<Region>,
}

fn asked() -> Result<Asked, String> {
    let mut a = Asked::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let place = match arg.to_str() {
            Some("--map") => &mut a.map,
            Some("--su") => &mut a.su,
            Some("--against") => &mut a.against,
            Some("--against-map") => &mut a.against_map,
            Some("--against-su") => &mut a.against_su,
            Some("--region") => {
                let text = args.next().ok_or("--region needs a memory, like FLASH=0x08000000+512K.")?;
                a.regions.push(Region::parse(&text.to_string_lossy())?);
                continue;
            }
            Some(s) if s.starts_with("--") => return Err(format!("{s} is not known here.")),
            _ => {
                a.program = Some(arg.into());
                continue;
            }
        };
        *place = Some(args.next().ok_or_else(|| format!("{} needs a path.", arg.to_string_lossy()))?.into());
    }
    Ok(a)
}

fn changes(title: &str, all: &[Change]) {
    println!("\n{title}: {} changed", all.len());
    for c in all.iter().take(MOST) {
        let n = |v: Option<u64>| v.map_or("-".into(), |v| v.to_string());
        println!("{:>+8} B  {:>7} -> {:<7} {} {}", c.delta(), n(c.before), n(c.after), c.name, c.file.as_deref().unwrap_or(""));
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    let a = asked()?;
    let elf = Elf::open(a.program.as_deref().ok_or("Which program? Give the path of an .elf file.")?)?;
    let map = a.map.as_deref().map(Map::open).transpose()?;

    let all = total(&elf);
    println!("{}, {} bits. Flash {} B, RAM {} B", elf.processor(), elf.bits, all.flash, all.ram);
    elf.notes.iter().for_each(|n| println!("  note: {n}"));

    println!("\nSections");
    for s in elf.sections.iter().filter(|s| s.class != Class::NotLoaded && s.size > 0) {
        let load = if s.load == s.address { String::new() } else { format!("  stored at {:#010x}", s.load) };
        println!("{:>8} B  {:#010x}  {:<9} {}{load}", s.size, s.address, format!("{:?}", s.class), s.name);
    }

    let regions = if a.regions.is_empty() { map.as_ref().map(|m| m.regions.clone()).unwrap_or_default() } else { a.regions };
    if !regions.is_empty() {
        println!("\nMemories");
        let (full, outside) = region_use(&elf, &regions);
        for r in full {
            let over = if r.over > 0 { format!(", {} B too many", r.over) } else { String::new() };
            println!("{:>8} of {} B  {:.2} %  {}{over}", r.reach, r.region.length, r.percent().unwrap_or(0.0), r.region.name);
        }
        outside.iter().for_each(|s| println!("  note: {s} is in none of them."));
    }

    let mut pieces = elf.pieces();
    pieces.retain(|s| s.section.is_some_and(|i| elf.sections[i].class != Class::NotLoaded));
    pieces.sort_by_key(|s| std::cmp::Reverse(s.size));
    println!("\nSymbols: {}, the largest first", pieces.len());
    for s in pieces.iter().take(MOST) {
        println!("{:>8} B  {:#010x}  {} {}", s.size, s.address, s.name, s.file.as_deref().unwrap_or(""));
    }

    let files = map.as_ref().map(|m| by_file(&elf, m));
    if let Some(f) = &files {
        println!("\nFiles: flash, RAM");
        for x in f.files.iter().take(MOST) {
            println!("{:>8} B {:>8} B  {}", x.bytes.flash, x.bytes.ram, x.name);
        }
        println!("{:>8} B {:>8} B  of no file: padding, and room kept by the linker script", f.rest.flash, f.rest.ram);
        f.notes.iter().for_each(|n| println!("  note: {n}"));
    }

    let stacks = a.su.as_deref().map(Stacks::folder).transpose()?;
    if let Some(s) = &stacks {
        println!("\nStack of each function alone, from {} files", s.files);
        for f in s.frames.iter().take(MOST) {
            let more = if f.growth == Growth::Unbounded { " or more" } else { "" };
            println!("{:>8} B{more}  {} {}:{}", f.bytes, f.function, f.path, f.line.unwrap_or(0));
        }
        s.notes.iter().for_each(|n| println!("  note: {n}"));
    }

    if let Some(old) = a.against.as_deref() {
        let old = Elf::open(old)?;
        let d = compare(&old, &elf);
        let more = |a: u64, b: u64| i128::from(a) - i128::from(b);
        println!("\nAgainst the other build: flash {:+} B, RAM {:+} B", more(d.after.flash, d.before.flash), more(d.after.ram, d.before.ram));
        changes("Sections", &d.sections);
        changes("Symbols", &d.symbols);
        if let (Some(m), Some(now)) = (a.against_map.as_deref(), &files) {
            let all = compare_files(&by_file(&old, &Map::open(m)?), now);
            println!("\nFiles: {} changed (flash, RAM)", all.len());
            for c in all.iter().take(MOST) {
                println!("{:>+8} B {:>+8} B  {}", c.delta().0, c.delta().1, c.name);
            }
        }
    }
    if let (Some(old), Some(now)) = (a.against_su.as_deref(), &stacks) {
        changes("Stack", &compare_stacks(&Stacks::folder(old)?, now));
    }
    Ok(())
}

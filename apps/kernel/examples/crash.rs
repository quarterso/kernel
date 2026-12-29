//! From the registers of a crash and an ELF to the line. For checking Kernel against other programs.
//!   crash look firmware.elf < registers.txt         (- for no ELF)
//!   crash page firmware.elf OUT.html < registers.txt
//!   crash places firmware.elf < addresses.txt
//! `places` prints for every address: the address, a remark, and for each function there, innermost first, name, file
//! and line.

use std::io::Read;
use std::path::Path;

use kernel::crash::{look, program::Program, read::read, say};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [what, elf, ..] = &args[..] else { return Err("look, page or places, and an ELF".into()) };
    let mut text = String::new();
    std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string())?;
    let p = if elf == "-" { None } else { Some(Program::open(Path::new(elf))?) };
    if what == "places" {
        let all: Vec<u32> = text.lines().filter_map(|l| u32::from_str_radix(l.trim().trim_start_matches("0x"), 16).ok()).collect();
        for x in p.ok_or("places needs an ELF")?.places(&all) {
            let f = x.frames.iter().map(|f| format!("\t{}\t{}\t{}", f.function, f.file, f.line)).collect::<String>();
            println!("{:#x}\t{}{f}", x.address, if x.why.is_empty() { "-" } else { &x.why });
        }
        return Ok(());
    }
    let c = read(&text);
    let a = look(&c, p.as_ref(), None, &[]);
    if let (true, Some(to)) = (what == "page", args.get(2)) {
        return std::fs::write(to, quarter_report::page::page(&say::report(&c, &a, p.as_ref(), &text, ""))).map_err(|e| e.to_string());
    }
    print!("{}", say::words(&c, &a, p.as_ref()));
    Ok(())
}

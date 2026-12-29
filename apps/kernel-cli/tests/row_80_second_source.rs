//! Row 80, part compatibility and a second source, through the program: a made-up KiCad board with the part U1, the build
//! that runs on it, and two parts that might take its place. The build is
//! an ELF that is kept in this repository: more than 64 bytes of flash and less than 4096.

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;

const BOARD: &str = r#"(kicad_pcb (version 20240108) (net 1 "/VDD") (net 2 "/SCL") (net 3 "/LED")
  (footprint "QFN" (layer "F.Cu") (property "Reference" "U1" (at 0 0)) (property "Value" "OLD1" (at 0 0))
    (pad "1" smd rect (net 1 "/VDD") (pinfunction "VDD")) (pad "2" smd rect (net 2 "/SCL") (pinfunction "PB6")) (pad "3" smd rect (net 3 "/LED") (pinfunction "PA5"))))
"#;
const PARTS: &str = "part,parameter,value,unit\nOLD1,vdd,1.8..3.6,V\nOLD1,flash,4096,B\nOLD1,ram,4000,MiB\nOLD1,package,QFN32,\nGOOD,vdd,1.7..3.6,V\nGOOD,flash,4096,B\nGOOD,ram,4000,MiB\nGOOD,package,QFN32,\nBAD,vdd,1.8..3.6,V\nBAD,flash,64,B\nBAD,ram,4000,MiB\nBAD,package,LQFP32,\n";
const NEEDS: &str = "parameter,rule,value,unit\nvdd,covers,1.8..3.3,V\nflash,>=,64,B\nram,>=,1,MiB\n";
const PINS: &str = "part,pin,function\nOLD1,1,VDD\nOLD1,2,PB6\nOLD1,3,PA5\nGOOD,1,VDD\nGOOD,2,PB6\nGOOD,3,PA5\nBAD,1,VDD\nBAD,2,PB6\nBAD,3,PA4\n";

#[test]
fn row_80_a_second_source_is_held_against_the_needs_the_board_and_the_build() {
    let p = Project::new("parts80", &[("b.kicad_pcb", BOARD), ("parts.csv", PARTS), ("needs.csv", NEEDS), ("pins.csv", PINS)]);
    let ask = |part: &str| p.cli(&["part-check", "parts.csv", "--needs", "needs.csv", "--part", part, "--instead-of", "OLD1", "--pins", "pins.csv", "--board", "b.kicad_pcb", "--ref", "U1", "--elf", concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/elf-size/tests/data/gnu-x64-v1.elf")]);
    let (code, out) = ask("GOOD");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("it is OLD1") && out.contains("3 pins, the same functions") && out.contains("GOOD flash holds the build"), "{out}");
    // Another package, another function on pin 3, and 64 bytes of flash.
    let (code, out) = ask("BAD");
    assert!(code == 3 && out.contains("BAD package") && out.contains("BAD pin 3"), "{out}");
    assert!(out.lines().any(|l| l.starts_with("FAIL") && l.contains("BAD flash holds the build")), "{out}");
    // A pad that the board wires and the table does not have, a package that is not written, and a board with another part.
    p.put("pins.csv", &PINS.replace("OLD1,3,PA5\n", "").replace("GOOD,3,PA5\n", ""));
    let (code, out) = ask("GOOD");
    assert!(code == 5 && out.contains("wires it to") && out.contains("no pin 3 of OLD1"), "{out}");
    p.put("pins.csv", PINS);
    p.put("parts.csv", &PARTS.replace("GOOD,package,QFN32,\n", ""));
    assert_eq!(ask("GOOD").0, 5);
    p.put("parts.csv", PARTS);
    // A wire that nobody named is a wire too.
    p.put("b.kicad_pcb", &BOARD.replace("(pad \"3\"", "(pad \"4\" smd rect (net 4 \"Net-(U1-PB7)\") (pinfunction \"PB7\")) (pad \"3\""));
    let (code, out) = ask("GOOD");
    assert!(code == 5 && out.contains("no pin 4 of OLD1"), "{out}");
    p.put("b.kicad_pcb", &BOARD.replace("OLD1", "OTHER"));
    let (code, out) = ask("GOOD");
    assert!(code == 3 && out.contains("it is OTHER, not OLD1"), "{out}");
}

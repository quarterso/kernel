//! Row 139, a hardware-software interface specification, through the program: written from tables, and held against a
//! made-up KiCad board and a real program with its interrupt handler.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, host_elf, run};

const BOARD: &str = r#"(kicad_pcb (version 20240108) (net 1 "GND") (net 2 "/MCU/LED") (net 3 "/CONSOLE_RX")
  (footprint "LQFP" (layer "F.Cu") (property "Reference" "U1" (at 0 0)) (property "Value" "X1" (at 0 0))
    (pad "1" smd rect (net 1 "GND") (pinfunction "VSS")) (pad "21" smd rect (net 2 "/MCU/LED") (pinfunction "PA5/SPI1_SCK")) (pad "17" smd rect (net 3 "/CONSOLE_RX") (pinfunction "PA3"))))
"#;
const SIGNALS: &str = "signal,pin,direction,level,reset-state,active,peripheral,description\nGND,1,power,0V,0V,-,-,ground\nLED,PA5,out,3V3,low,high,GPIO,status\nCONSOLE_RX,PA3,in,3V3,input,low,USART2,console\n";
const IRQ: &str = "interrupt,source,priority,latency,handler\nUSART2,byte received,5,100us,USART2_IRQHandler\n";
const MEMORY: &str = "region,start,size,use\nSRAM,0x20000000,0x1000,data\nDMA,0x20001000,0x100,buffers\n";

#[test]
fn row_139_the_specification_is_written_and_agrees_with_the_board_and_the_build() {
    if !host_elf() {
        return;
    }
    let p = Project::new("hsi139", &[("b.kicad_pcb", BOARD), ("s.csv", SIGNALS), ("i.csv", IRQ), ("m.csv", MEMORY), ("fw.c", "void USART2_IRQHandler(void) {}\nint main(void) { return 0; }\n")]);
    run("gcc", &["fw.c", "-o", "fw.elf"], &p.root);
    let ask = |more: &[&str]| p.cli(&[&["hsi", "--signals", "s.csv", "--interrupts", "i.csv", "--memory", "m.csv", "--elf", "fw.elf", "--board", "b.kicad_pcb", "--ref", "U1"][..], more].concat());
    let (code, out) = ask(&["--out", "hsi.md"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("3, each on its net at U1"), "{out}");
    let doc = p.read("hsi.md");
    for part in ["## Signals", "| LED | PA5 | out | 3V3 | low | high | GPIO | status |", "## Interrupts", "| USART2 | byte received | 5 | 100us | USART2_IRQHandler |", "## Memory map", "| DMA | 0x20001000 | 0x100 | buffers |", "None."] {
        assert!(doc.contains(part), "{part} is not in:\n{doc}");
    }
    let changed = |file: &str, whole: &str, from: &str, to: &str, holds: &str| {
        assert!(whole.contains(from), "{from}");
        p.put(file, &whole.replace(from, to));
        let (code, out) = ask(&[]);
        assert!(code == 3 && out.contains(holds), "{holds}: {code} {out}");
        p.put(file, whole);
    };
    changed("s.csv", SIGNALS, "LED,PA5", "LED,PA6", "U1 has no pin PA6");
    changed("s.csv", SIGNALS, "LED,PA5", "MOTOR,PA5", "pin PA5 is on the net MCU/LED");
    changed("s.csv", SIGNALS, "CONSOLE_RX,PA3,in,3V3,input,low,USART2,console\n", "", "Net CONSOLE_RX");
    changed("s.csv", SIGNALS, "3V3,low,high", "3V3,,high", "not written: reset-state");
    changed("i.csv", IRQ, "USART2_IRQHandler", "USART3_IRQHandler", "no such symbol");
    changed("m.csv", MEMORY, "0x20001000", "0x20000800", "overlaps SRAM");
    p.put("b.kicad_pcb", &BOARD.replace("(pad \"21\"", "(pad \"22\" smd rect (net 4 \"Net-(U1-PA6)\") (pinfunction \"PA6\")) (pad \"21\""));
    let (code, out) = ask(&[]);
    assert!(code == 5 && out.contains("Pad 22 of U1"), "{out}");
    p.put("b.kicad_pcb", BOARD);
    assert_eq!(p.cli(&["hsi", "--signals", "s.csv", "--board", "b.kicad_pcb", "--ref", "U9"]).0, 2);
}

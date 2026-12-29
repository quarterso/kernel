//! Row 76, a peripheral driver from a datasheet, through the program: the tables of a made-up temperature sensor become a
//! driver, which is built with the C compiler and run against a sensor in memory. By hand: the value is 12 bits, left
//! aligned, 0.0625 degrees each. 25 degrees is 400 = 0x190, so the register holds 0x1900. -25 degrees is -400, in 12 bits
//! 0xE70, so 0xE700. The humidity is 8 bits, 0.5 % each, from -6 %: 112 is 50 %.

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run, tools};

const REGS: &str = "register,address,bits,reset,access,field,field-bits,meaning\nID,0x0F,8,0x5A,r,,,\nCTRL,0x20,8,0x00,rw,POWER,7,on\nCTRL,0x20,8,0x00,rw,RATE,1:0,samples per second\nTEMP,0x2A,16,,r,,,\nHUM,0x28,8,,r,,,\nLIMIT,0x30,16,0x0000,rw,,,\n";
const INIT: &str = "step,register,field,value,timeout-ms\nexpect,ID,,0x5A,\nwrite,CTRL,RATE,2,\nwrite,CTRL,POWER,1,\nwait-ms,,,5,\n";
const READS: &str = "name,register,signed,shift,scale,offset,unit\ntemperature,TEMP,yes,4,0.0625,0,degC\nhumidity,HUM,no,0,0.5,-6,%\n";

/// The sensor in memory. `seen` is the last address byte of a read.
const MAIN: &str = "#include <stdio.h>
#include \"th.h\"
static uint8_t mem[256];
static uint8_t seen;
static uint32_t waited;
static int rd(void *c, uint8_t r, uint8_t *p, uint8_t n) { (void)c; seen = r; for (int i = 0; i < n; i++) p[i] = mem[(r & 0x7F) + i]; return 0; }
static int wr(void *c, uint8_t r, const uint8_t *p, uint8_t n) { (void)c; for (int i = 0; i < n; i++) mem[r + i] = p[i]; return 0; }
static void dl(void *c, uint32_t ms) { (void)c; waited += ms; }
int main(void)
{
    th_bus b = { rd, wr, dl, 0 };
    float t = 0, h = 0;
    mem[0x0F] = 0x5A;
    int begun = th_init(&b);
    mem[0x2A] = FIRST_A; mem[0x2B] = SECOND_A; mem[0x28] = 112;
    th_get_temperature(&b, &t);
    th_get_humidity(&b, &h);
    printf(\"%d %02X %u %.2f %.2f \", begun, mem[0x20], (unsigned)waited, (double)t, (double)h);
    mem[0x2A] = FIRST_B; mem[0x2B] = SECOND_B;
    th_get_temperature(&b, &t);
    th_write(&b, TH_REG_LIMIT, 0x1234);
    printf(\"%.2f %02X%02X %02X\\n\", (double)t, mem[0x30], mem[0x31], seen);
    return 0;
}
";

#[test]
fn row_76_a_driver_from_the_tables_starts_the_part_and_gives_its_values_in_units() {
    if !tools(&["gcc"]) {
        return;
    }
    let p = Project::new("driver76", &[("regs.csv", REGS), ("init.csv", INIT), ("reads.csv", READS), ("main.c", MAIN)]);
    // CTRL ends as POWER in bit 7 and 2 in bits 1:0: 0x82. The last read is of TEMP, on SPI with bit 7: 0xAA.
    let ways: [(&str, &[&str], [&str; 4], &str); 3] = [
        ("high", &["--bus", "i2c"], ["0x19", "0x00", "0xE7", "0x00"], "0 82 5 25.00 50.00 -25.00 1234 2A\n"),
        ("low", &["--bus", "i2c", "--order", "low-first"], ["0x00", "0x19", "0x00", "0xE7"], "0 82 5 25.00 50.00 -25.00 3412 2A\n"),
        ("spi", &["--bus", "spi"], ["0x19", "0x00", "0xE7", "0x00"], "0 82 5 25.00 50.00 -25.00 1234 AA\n"),
    ];
    for (out, bus, bytes, want) in ways {
        let (code, said) = p.cli(&[&["driver", "regs.csv", "--name", "th", "--init", "init.csv", "--reads", "reads.csv", "--out", out][..], bus].concat());
        assert_eq!(code, 0, "{said}");
        let given: Vec<String> = ["FIRST_A", "SECOND_A", "FIRST_B", "SECOND_B"].iter().zip(bytes).map(|(n, b)| format!("-D{n}={b}")).collect();
        let source = format!("{out}/th.c");
        let mut args = vec!["-std=c99", "-Wall", "-Wextra", "-Werror", "-I", out, "-o", "t", "main.c", &source];
        args.extend(given.iter().map(String::as_str));
        run("gcc", &args, &p.root);
        assert_eq!(run(p.root.join("t").to_str().unwrap(), &[], &p.root), want, "{out}");
    }
    // What the tables cannot mean is refused, and nothing is written.
    for (reads, why) in [("t,GONE,yes,4,1,0,C", "no register GONE"), ("t,TEMP,yes,16,1,0,C", "is not 0 to 15"), ("t,TEMP,maybe,0,1,0,C", "yes or no"), ("t,TEMP,no,0,0,0,C", "scale of 0"), ("t,TEMP,no,0,1e-60,0,C", "too small for a float"), ("t,TEMP,no,0,1,1e60,C", "too large")] {
        p.put("bad.csv", &format!("name,register,signed,shift,scale,offset,unit\n{reads}\n"));
        let (code, said) = p.cli(&["driver", "regs.csv", "--name", "th", "--bus", "i2c", "--reads", "bad.csv", "--out", "no"]);
        assert!(code == 2 && said.contains(why), "{said}");
        assert!(!p.root.join("no").exists());
    }
}

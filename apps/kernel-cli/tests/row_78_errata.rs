//! Row 78, the errata of the chip's own revision, through the program. The sheet, the identity table and the code are made
//! up. By hand: 0x20016413 under the mask 0xFFFF0FFF is 0x20010413, which the table gives as revision Z.

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;

const IDS: &str = "chip,mask,value,revision\nX1,0xFFFF0FFF,0x10000413,A\nX1,0xFFFF0FFF,0x20010413,Z\nX2,0xFFFF0FFF,0x20010413,Q\n";
const SHEET: &str = "id,chip,revisions,peripheral,summary,status,where\nES1,X1,Z,I2C,bus hangs,done,src/i2c.c\nES2,X1,A,SPI,only the first silicon,open,\nES3,X1,all,ADC,offset,open,\n";
const I2C: &str = "/* ES1: reset the bus; HAL_ADC_Start is not called */\n#define I2C_RESET() (I2C1->CR1 |= 1u << 15)\nvoid bus(void) { I2C_RESET(); }\n";

#[test]
fn row_78_the_errata_of_the_chip_that_is_there_are_held_against_the_code() {
    let p = Project::new("errata78", &[("ids.csv", IDS), ("sheet.csv", SHEET), ("fw/src/i2c.c", I2C), ("fw/Drivers/hal_adc.c", "void HAL_ADC_Start(void) {}\n")]);
    let ask = |id: &str, uses: &str| p.cli(&["errata", "sheet.csv", "--chip", "X1", "--idcode", id, "--ids", "ids.csv", "--uses", uses, "--repo", "fw"]);
    // Revision Z: ES1 has its workaround, ES2 is of revision A, ES3 is of the ADC, which only the vendor's folder and a
    // comment name.
    let (code, out) = ask("0x20016413", "I2C");
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("revision Z") && out.contains("apply to this revision: 2") && !out.contains("ES2") && out.contains("no source file of your own names it"), "{out}");
    // On revision A the SPI erratum is there. It is not used, and nothing handles it when it is.
    let (code, out) = ask("0x10000413", "I2C,SPI");
    assert!(code == 3 && out.contains("ES2") && out.contains("is open"), "{out}");
    // The code uses the ADC although the list of peripherals does not say so.
    p.put("fw/src/main.c", "void go(void) { HAL_ADC_Start(); }\n");
    let (code, out) = ask("0x20016413", "I2C");
    assert!(code == 5 && out.contains("src/main.c names it"), "{out}");
    // The same in the words of ESP-IDF and of Arduino, also in a component, and a folder with no code at all.
    p.put("fw/src/main.c", "void go(void) {}\n");
    for text in ["void go(void) { adc_oneshot_read(0, 0, 0); }\n", "int go(void) { return analogRead(3); }\n"] {
        p.put("fw/components/own/level.c", text);
        let (code, out) = ask("0x20016413", "I2C");
        assert!(code == 5 && out.contains("level.c names it"), "{out}");
    }
    p.put("fw/components/own/level.c", "int level;\n");
    assert_eq!(ask("0x20016413", "I2C").0, 0);
    p.put("empty/README", "\n");
    p.put("adc.csv", "id,chip,revisions,peripheral,summary,status,where\nES3,X1,all,ADC,offset,open,\n");
    let (code, out) = p.cli(&["errata", "adc.csv", "--chip", "X1", "--revision", "Z", "--uses", "I2C", "--repo", "empty"]);
    assert!(code == 5 && out.contains("no source file of your own to hold"), "{out}");
    let (code, out) = ask("0x20016413", "I2C,ADC");
    assert!(code == 3 && out.contains("ES3"), "{out}");
    // The workaround was taken out of the code.
    p.put("fw/src/main.c", "void go(void) {}\n");
    p.put("fw/src/i2c.c", "void bus(void) {}\n");
    let (code, out) = ask("0x20016413", "I2C");
    assert!(code == 3 && out.contains("does not name ES1"), "{out}");
    // A number of no revision, and a revision that is not the chip's.
    let (code, out) = ask("0x30016413", "I2C");
    assert!(code == 2 && out.contains("no row of X1"), "{out}");
    let (code, out) = p.cli(&["errata", "sheet.csv", "--chip", "X1", "--revision", "A", "--idcode", "0x20016413", "--ids", "ids.csv"]);
    assert!(code == 2 && out.contains("is of revision Z"), "{out}");
}

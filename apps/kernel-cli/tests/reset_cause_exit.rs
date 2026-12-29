//! `kernel-cli reset-cause` as a program. Hand work, bit by bit (the register as 32 bits; bit n has the value 2^n):
//! 0x24000000 = 0x20000000 (bit 29) + 0x04000000 (bit 26): on an STM32F4 that is IWDGRSTF and PINRSTF.
//! 0x0C000000 = bit 27 (PORRSTF) + bit 26 (PINRSTF). 0x00000100 = bit 8, not a flag on an F4. On an L4 0x08000000 is bit 27, BORRSTF,
//! and 0x01000000 is bit 24, FWRSTF; 0x00800000 is bit 23, RMVF, which is not a cause. nRF52: 0x2 is DOG (bit 1), 0x10000 is OFF
//! (bit 16), 0x100000 is bit 20: VBUS on the 52840 and not in the table of the 52832. ESP32: 0xf is RTCWDT_BROWN_OUT_RESET.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

fn rc(args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("reset-cause").args(args).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn log(chip: &str, text: &str, extra: &[&str]) -> (Option<i32>, String, String) {
    let p = std::env::temp_dir().join(format!("kernel-cli-reset-{}-{}.log", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&p, text).unwrap();
    let r = rc(&[&["--chip", chip, "--log", p.to_str().unwrap()][..], extra].concat());
    let _ = std::fs::remove_file(p);
    r
}

#[test]
fn stm32_flags_are_named_bit_by_bit() {
    let (code, out, err) = rc(&["--chip", "stm32f4", "--value", "0x24000000"]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("RCC_CSR = 0x24000000") && out.contains("PINRSTF: reset from the NRST pin") && out.contains("IWDGRSTF: independent watchdog reset") && out.contains("Several flags are set"), "{out}");
    assert!(!out.contains("PORRSTF") && out.contains("Decoded."), "{out}");
    let (code, out, _) = rc(&["--chip", "stm32f4", "--value", "0x0C000000"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("PORRSTF: power-on reset") && out.contains("PINRSTF"), "{out}");
    // The same number in decimal, and the bits that are not causes (LSION, LSIRDY, RMVF) set beside a flag.
    let (code, out, _) = rc(&["--chip", "stm32f4", "--value", &(0x2000_0000u32 + 0x0100_0003).to_string()]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("IWDGRSTF") && !out.contains("Not checked"), "{out}");
    // L4 has other bits: 27 is power-on or brown-out, 24 the firewall, 23 is RMVF.
    let (code, out, _) = rc(&["--chip", "stm32l4", "--value", "0x08000000"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("BORRSTF: power-on or brown-out reset (this chip does not tell them apart)"), "{out}");
    let (code, out, _) = rc(&["--chip", "stm32l4", "--value", "0x01800000"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("FWRSTF: firewall reset") && !out.contains("RMVF"), "{out}");
}

#[test]
fn an_unknown_bit_no_flag_or_an_unknown_chip_is_not_checked() {
    for (args, want) in [
        (vec!["--chip", "stm32f4", "--value", "0x00000100"], "bit 8 is set and is not a reset flag in the table of stm32f4"),
        (vec!["--chip", "stm32f4", "--value", "0x00000000"], "no reset flag is set in RCC_CSR"),
        (vec!["--chip", "stm32f4", "--value", "0x20000100"], "bit 8"),
        (vec!["--chip", "stm32l4", "--value", "0x00000004"], "bit 2"),
        (vec!["--chip", "nrf52832", "--value", "0x100000"], "bit 20 is set and is not a reset flag in the table of nrf52832"),
        (vec!["--chip", "esp32", "--value", "0x2"], "reset code 0x2 is not in the table"),
        (vec!["--chip", "rp2040", "--value", "0x100"], "the chip \"rp2040\" is not in the table"),
        (vec!["--chip", "stm32h7", "--value", "0x100"], "is not in the table"),
    ] {
        let (code, out, err) = rc(&args);
        assert_eq!((code, err.as_str()), (Some(5), ""), "{args:?}: {out}");
        assert!(out.contains("Not checked") && out.contains(want) && !out.contains("Decoded."), "{args:?}: wanted {want:?}: {out}");
    }
}

#[test]
fn nrf_and_esp32_codes_are_decoded() {
    for (v, want) in [("0x0", "(no flag): power-on or brown-out reset (no flag set)"), ("0x1", "RESETPIN"), ("0x2", "DOG: watchdog reset"), ("0x4", "SREQ"), ("0x8", "LOCKUP"), ("0x10000", "OFF: wake from System OFF"), ("0x40000", "DIF"), ("0x80000", "NFC")] {
        let (code, out, _) = rc(&["--chip", "nrf52832", "--value", v]);
        assert_eq!(code, Some(0), "{v}: {out}");
        assert!(out.contains(want), "{v}: {out}");
    }
    let (code, out, _) = rc(&["--chip", "nrf52840", "--value", "0x100000"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("VBUS"), "{out}");
    let (code, out, _) = rc(&["--chip", "esp32", "--value", "0xf"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("RTCWDT_BROWN_OUT_RESET: reset code 0xf"), "{out}");
    let (code, out, _) = rc(&["--chip", "ESP32", "--value", "15"]);
    assert_eq!(code, Some(0), "{out}");
}

#[test]
fn fail_on_ends_with_3_when_the_cause_is_there() {
    let (code, out, _) = rc(&["--chip", "stm32f4", "--value", "0x24000000", "--fail-on", "watchdog"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL: watchdog must not happen"), "{out}");
    let (code, out, _) = rc(&["--chip", "stm32f4", "--value", "0x24000000", "--fail-on", "brown-out,lockup"]);
    assert_eq!(code, Some(0), "{out}");
    // L4 cannot tell power-on from brown-out, so it counts for both.
    let (code, out, _) = rc(&["--chip", "stm32l4", "--value", "0x08000000", "--fail-on", "brown-out"]);
    assert_eq!(code, Some(3), "{out}");
    let (code, out, _) = rc(&["--chip", "nrf52832", "--value", "0", "--fail-on", "brown-out"]);
    assert_eq!(code, Some(3), "{out}");
}

#[test]
fn a_boot_log_is_counted() {
    let stm = "boot 1 RCC_CSR=0x0C000000\nhello world\nboot 2 RCC_CSR = 0x24000000\nboot 3 rcc_csr: 0x24000000\nother 0x24000000 line\n";
    let (code, out, err) = log("stm32f4", stm, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains("3 boots found") && out.contains("PINRSTF: 3") && out.contains("IWDGRSTF: 2") && out.contains("PORRSTF: 1"), "{out}");
    let (code, out, _) = log("stm32f4", stm, &["--fail-on", "watchdog"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL: watchdog happened in 2 of 3 boots"), "{out}");
    // A value that cannot be decoded in one boot is Not checked, and the rest are still counted.
    let (code, out, _) = log("stm32f4", &format!("{stm}boot 4 RCC_CSR=0x00000100\n"), &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("4 boots found") && out.contains("line 6: bit 8 is set"), "{out}");
    // The register named with no value after it is not skipped.
    let (code, out, _) = log("stm32f4", "RCC_CSR is read at start\nRCC_CSR=0x24000000\n", &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("line 1: RCC_CSR is named and no value follows"), "{out}");
    let esp = "ets Jul 29 2019 12:21:46\n\nrst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\nrun\nrst:0x7 (TG0WDT_SYS_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\nrst:0x7 (TG0WDT_SYS_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\n";
    let (code, out, _) = log("esp32", esp, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("3 boots found") && out.contains("TG0WDT_SYS_RESET: 2") && out.contains("POWERON_RESET: 1"), "{out}");
    let (code, out, _) = log("esp32", esp, &["--fail-on", "watchdog"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("watchdog happened in 2 of 3 boots"), "{out}");
    let (code, out, _) = log("esp32", "rst:0x1 (SW_RESET),boot:0x13\n", &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("the log says rst:0x1 (SW_RESET), the table says POWERON_RESET"), "{out}");
    let (code, out, _) = log("esp32", "rst:0x2 (WHAT_RESET)\nrst:0x1 (POWERON_RESET)\n", &[]);
    assert_eq!(code, Some(5), "{out}");
    // A log with no reset line is Not checked.
    let (code, out, _) = log("stm32f4", "just text\n", &[]);
    assert_eq!(code, Some(5), "{out}");
    assert!(out.contains("0 boots found") && out.contains("no reset line was found"), "{out}");
    let (code, out, _) = log("rp2040", "RCC_CSR=0x1\n", &[]);
    assert_eq!(code, Some(5), "{out}");
}

#[test]
fn bad_input_is_refused() {
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec![], "--chip is needed"),
        (vec!["--chip", "stm32f4"], "give --value or --log"),
        (vec!["--chip", "stm32f4", "--value", "0x1", "--log", "x"], "give --value or --log"),
        (vec!["--chip", "stm32f4", "--value", "xyz"], "is not a register value"),
        (vec!["--chip", "stm32f4", "--value", "-1"], "is not a register value"),
        (vec!["--chip", "stm32f4", "--value", "0x1FFFFFFFF"], "is not a register value"),
        (vec!["--chip", "stm32f4", "--value", "NaN"], "is not a register value"),
        (vec!["--chip", "stm32f4", "--value", "0x"], "is not a register value"),
        (vec!["--chip", "stm32f4", "--value", "1.5"], "is not a register value"),
        (vec!["--chip", "stm32f4", "--value", "0x1", "--fail-on", "fire"], "is not a cause"),
        (vec!["--chip", "stm32f4", "--value", "0x1", "--fail-on", ""], "is not a cause"),
        (vec!["--chip", "stm32f4", "--value", "0x1", "--nope"], "not an option"),
        (vec!["--chip", "stm32f4", "--value", "0x1", "stray"], "is not an option"),
        (vec!["--chip", "stm32f4", "--log", "/no/such/file.log"], "cannot be read"),
    ];
    for (args, want) in cases {
        let (code, out, err) = rc(&args);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{args:?}: {err}");
        assert!(err.contains(want), "{args:?}: wanted {want:?}, got {err}");
    }
    let (code, _, err) = log("stm32f4", "", &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("is empty"), "{err}");
}

#[test]
fn json_has_the_answers() {
    let (code, out, _) = rc(&["--chip", "stm32f4", "--value", "0x24000000", "--fail-on", "watchdog", "--json"]);
    assert_eq!(code, Some(3), "{out}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!((v["exit"].as_i64(), v["value"].as_u64(), v["flags"].as_array().map(Vec::len)), (Some(3), Some(0x2400_0000), Some(2)));
}

// ESP-IDF reports its brown-out detector and its watchdogs as a text line and then restarts with a software reset, so the ROM
// line alone says rst:0xc. 0xc is 12, SW_CPU_RESET, a software cause: the other cause is only in the text line before it.
#[test]
fn an_esp32_fault_printed_before_a_software_reset_is_counted() {
    let sw = "rst:0xc (SW_CPU_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\n";
    for (line, cause) in [
        ("Brownout detector was triggered", "brown-out"),
        ("Guru Meditation Error: Core  1 panic'ed (Interrupt wdt timeout on CPU1). ", "watchdog"),
        ("E (10304) task_wdt: Task watchdog got triggered. The following tasks did not reset the watchdog in time:", "watchdog"),
    ] {
        let (code, out, err) = log("esp32", &format!("{line}\n\n{sw}"), &["--fail-on", cause]);
        assert_eq!((code, err.as_str()), (Some(3), ""), "{line}: {out}");
        assert!(out.contains("1 boot found") && out.contains(&format!("FAIL: {cause} happened in 1 of 1 boots")) && !out.contains("Decoded."), "{line}: {out}");
        // Without --fail-on the line is still named.
        let (code, out, _) = log("esp32", &format!("{line}\n\n{sw}"), &[]);
        assert_eq!(code, Some(0), "{line}: {out}");
        assert!(out.contains(&format!("{cause}: printed by the firmware before 1 reset")), "{line}: {out}");
    }
    // The line belongs to the reset that follows it, not to the boots after that one, and it is counted once for one boot.
    let two = format!("Brownout detector was triggered\nBrownout detector was triggered\n{sw}{sw}");
    let (code, out, _) = log("esp32", &two, &["--fail-on", "brown-out"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL: brown-out happened in 1 of 2 boots"), "{out}");
    // A log that ends before the next reset line still shows the fault.
    let (code, out, _) = log("esp32", "rst:0x1 (POWERON_RESET),boot:0x13\nrun\nBrownout detector was triggered\n", &["--fail-on", "brown-out"]);
    assert_eq!(code, Some(3), "{out}");
    assert!(out.contains("FAIL: brown-out is printed after the last reset line"), "{out}");
    // A software reset with no such line, and another panic, are a software reset only.
    for text in [sw.to_string(), format!("Guru Meditation Error: Core  0 panic'ed (LoadProhibited). Exception was unhandled.\n{sw}")] {
        let (code, out, _) = log("esp32", &text, &["--fail-on", "brown-out,watchdog"]);
        assert_eq!(code, Some(0), "{out}");
    }
}

#[test]
fn an_esp32_software_reset_value_says_what_it_can_hide() {
    for v in ["0x3", "0xc"] {
        let (code, out, _) = rc(&["--chip", "esp32", "--value", v]);
        assert_eq!(code, Some(0), "{v}: {out}");
        assert!(out.contains("A software reset can hide a brown-out or a watchdog"), "{v}: {out}");
        let (_, out, _) = rc(&["--chip", "esp32", "--value", v, "--json"]);
        let j: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(j["caveat"].as_str().is_some_and(|c| c.contains("can hide a brown-out or a watchdog")), "{v}: {out}");
    }
    for args in [["--chip", "esp32", "--value", "0x1"], ["--chip", "stm32f4", "--value", "0x10000000"]] {
        let (_, out, _) = rc(&args);
        assert!(!out.contains("can hide"), "{args:?}: {out}");
    }
}

/// EXT_CPU_RESET is the second core being reset by the first (ESP-IDF, esp32/rom/rtc.h: "for APP CPU, reseted by PRO CPU").
#[test]
fn an_esp32_core_reset_by_the_other_is_no_reset_from_the_pin() {
    let text = "rst:0xe (EXT_CPU_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\n";
    let (code, out, _) = log("esp32", text, &["--fail-on", "pin"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("EXT_CPU_RESET: 1"), "{out}");
    assert_eq!(log("esp32", text, &["--fail-on", "other"]).0, Some(3));
}

//! The cause of a reset, from a register value or a saved boot log: `kernel-cli reset-cause --chip stm32f4 --value 0x24000000`,
//! `kernel-cli reset-cause --chip esp32 --log boot.log [--fail-on watchdog,brown-out]`.
//!
//! Chips (a chip not in this list is Not checked, never guessed):
//! - `stm32f4`: RCC_CSR, bits 26 PINRSTF, 27 PORRSTF, 25 BORRSTF, 28 SFTRSTF, 29 IWDGRSTF, 30 WWDGRSTF, 31 LPWRRSTF; bits 0 (LSION),
//!   1 (LSIRDY) and 24 (RMVF) are not causes. BORRSTF is set by every power-on too (RM0090, RCC_CSR bit 25), so it counts as a
//!   brown-out only when PORRSTF is not set.
//! - `stm32l4`: RCC_CSR, bits 24 FWRSTF, 25 OBLRSTF, 26 PINRSTF, 27 BORRSTF (power-on or brown-out: not told apart), 28 SFTRSTF,
//!   29 IWDGRSTF, 30 WWDGRSTF, 31 LPWRRSTF; bits 0, 1, 8 to 11 (MSISRANGE) and 23 (RMVF) are not causes.
//! - `nrf52832` and `nrf52840`: RESETREAS, bits 0 RESETPIN, 1 DOG, 2 SREQ, 3 LOCKUP, 16 OFF, 17 LPCOMP, 18 DIF, 19 NFC, and on the 52840
//!   20 VBUS. No bit set means power-on or brown-out.
//! - `esp32`: the reset reason code of the boot ROM (`rst:0x1 (POWERON_RESET)` in the boot log), codes 1 and 3 to 16.
//!
//! The tables are written from the chips' reference manuals as the author knows them and were not checked against the manuals
//! here: check a table against the manual of your part before it decides a release. RP2040 and every other chip are not in it.
//!
//! `--value` is the register as a number (`0x24000000` or decimal). The flags stay set until the firmware clears them (RMVF on the
//! STM32), and a power-on sets several: the output lists every flag set and does not pick one. A bit that is not in the table, and a
//! value with no flag set where a flag is needed, make the answer Not checked.
//!
//! `--log FILE` is a saved boot log with one register value for each boot: a line with `RCC_CSR` (STM32) or `RESETREAS` (nRF52)
//! then `=` or `:` and a hex value, or the ROM line of an ESP32. Each boot is decoded and the causes are counted. A line that names
//! the register and has no value, or an ESP32 line whose code and name do not agree, is Not checked; other lines are ignored.
//!
//! ESP-IDF reports its brown-out detector and its interrupt and task watchdogs as a text line and may then restart with a software
//! reset, so the ROM line does not show them. In an ESP32 log each such line adds its cause to the reset that follows it. A line
//! with no reset after it counts too. With `--value` there is no text to read, and a software reset says that it can hide one.
//!
//! `--fail-on a,b` names causes that must not happen: `power-on`, `brown-out`, `pin`, `software`, `watchdog`, `lockup`, `low-power`,
//! `wake`, `debug`, `option-bytes`, `firewall`, `other`. A reset with one of them ends with 3. A flag that cannot be told apart
//! (L4 BORRSTF is power-on or brown-out) counts for both.
//!
//! The fault handler is not part of this command: what a crash dump says (fault status registers, the faulting address) is read by
//! Kernel's crash page, and this command does not read a dump or look for a handler in the firmware.
//!
//! Exit 0 decoded (and none of `--fail-on`), 3 a `--fail-on` cause happened, 5 not checked, 2 bad input.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use crate::field;

pub const USAGE: &str = "kernel-cli reset-cause --chip CHIP (--value 0x24000000 | --log BOOT.log) [--fail-on watchdog,brown-out] [--json]\n\n  --chip     stm32f4, stm32l4, nrf52832, nrf52840, esp32 (others are Not checked)\n  --value    the reset register (RCC_CSR, RESETREAS) or the ESP32 reset code, as 0x... or decimal\n  --log      a saved boot log: lines with RCC_CSR=0x..., RESETREAS=0x... or the ESP32 ROM line rst:0x1 (POWERON_RESET) with the ESP-IDF brown-out and watchdog lines before it\n  --fail-on  causes that must not happen: power-on, brown-out, pin, software, watchdog, lockup, low-power, wake, debug, option-bytes, firewall, other\n\nExit 0 decoded, 3 a --fail-on cause happened, 5 not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// bit, name, meaning, causes
type Flag = (u8, &'static str, &'static str, &'static [&'static str]);

struct Chip {
    name: &'static str,
    register: &'static str,
    flags: &'static [Flag],
    /// Bits that are set in normal use and are not causes.
    quiet: &'static [u8],
    /// What a register with no flag set means, if the chip says.
    none: Option<(&'static str, &'static [&'static str])>,
}

const F4: Chip = Chip {
    name: "stm32f4",
    register: "RCC_CSR",
    flags: &[
        (25, "BORRSTF", "brown-out reset (also set by power-on)", &["brown-out"]),
        (26, "PINRSTF", "reset from the NRST pin", &["pin"]),
        (27, "PORRSTF", "power-on reset", &["power-on"]),
        (28, "SFTRSTF", "software reset", &["software"]),
        (29, "IWDGRSTF", "independent watchdog reset", &["watchdog"]),
        (30, "WWDGRSTF", "window watchdog reset", &["watchdog"]),
        (31, "LPWRRSTF", "low-power management reset", &["low-power"]),
    ],
    quiet: &[0, 1, 24],
    none: None,
};

const L4: Chip = Chip {
    name: "stm32l4",
    register: "RCC_CSR",
    flags: &[
        (24, "FWRSTF", "firewall reset", &["firewall"]),
        (25, "OBLRSTF", "option byte loader reset", &["option-bytes"]),
        (26, "PINRSTF", "reset from the NRST pin", &["pin"]),
        (27, "BORRSTF", "power-on or brown-out reset (this chip does not tell them apart)", &["power-on", "brown-out"]),
        (28, "SFTRSTF", "software reset", &["software"]),
        (29, "IWDGRSTF", "independent watchdog reset", &["watchdog"]),
        (30, "WWDGRSTF", "window watchdog reset", &["watchdog"]),
        (31, "LPWRRSTF", "low-power management reset", &["low-power"]),
    ],
    quiet: &[0, 1, 8, 9, 10, 11, 23],
    none: None,
};

const NRF_COMMON: [Flag; 8] = [
    (0, "RESETPIN", "reset from the pin", &["pin"]),
    (1, "DOG", "watchdog reset", &["watchdog"]),
    (2, "SREQ", "software reset", &["software"]),
    (3, "LOCKUP", "CPU lockup reset", &["lockup"]),
    (16, "OFF", "wake from System OFF by the DETECT signal", &["wake"]),
    (17, "LPCOMP", "wake from System OFF by the comparator", &["wake"]),
    (18, "DIF", "wake into debug interface mode", &["debug"]),
    (19, "NFC", "wake by an NFC field", &["wake"]),
];

const NRF832: Chip = Chip { name: "nrf52832", register: "RESETREAS", flags: &NRF_COMMON, quiet: &[], none: Some(("power-on or brown-out reset (no flag set)", &["power-on", "brown-out"])) };

const NRF840_FLAGS: [Flag; 9] = [
    NRF_COMMON[0], NRF_COMMON[1], NRF_COMMON[2], NRF_COMMON[3], NRF_COMMON[4], NRF_COMMON[5], NRF_COMMON[6], NRF_COMMON[7],
    (20, "VBUS", "wake by VBUS on USB power", &["wake"]),
];

const NRF840: Chip = Chip { name: "nrf52840", register: "RESETREAS", flags: &NRF840_FLAGS, quiet: &[], none: Some(("power-on or brown-out reset (no flag set)", &["power-on", "brown-out"])) };

/// The ESP32 boot ROM codes: code, name, cause.
const ESP32: [(u32, &str, &str); 15] = [
    (1, "POWERON_RESET", "power-on"),
    (3, "SW_RESET", "software"),
    (4, "OWDT_RESET", "watchdog"),
    (5, "DEEPSLEEP_RESET", "wake"),
    (6, "SDIO_RESET", "other"),
    (7, "TG0WDT_SYS_RESET", "watchdog"),
    (8, "TG1WDT_SYS_RESET", "watchdog"),
    (9, "RTCWDT_SYS_RESET", "watchdog"),
    (10, "INTRUSION_RESET", "other"),
    (11, "TGWDT_CPU_RESET", "watchdog"),
    (12, "SW_CPU_RESET", "software"),
    (13, "RTCWDT_CPU_RESET", "watchdog"),
    // No pin: the first core of the chip resets the second one (ESP-IDF, esp32/rom/rtc.h).
    (14, "EXT_CPU_RESET", "other"),
    (15, "RTCWDT_BROWN_OUT_RESET", "brown-out"),
    (16, "RTCWDT_RTC_RESET", "watchdog"),
];

/// The lines ESP-IDF prints before it restarts, and the cause each one tells.
const ESP32_PRINTED: [(&str, &str); 3] = [("Brownout detector was triggered", "brown-out"), ("Interrupt wdt timeout", "watchdog"), ("Task watchdog got triggered", "watchdog")];

const CAUSES: [&str; 12] = ["power-on", "brown-out", "pin", "software", "watchdog", "lockup", "low-power", "wake", "debug", "option-bytes", "firewall", "other"];

fn chip(name: &str) -> Option<&'static Chip> {
    [&F4, &L4, &NRF832, &NRF840].into_iter().find(|c| c.name == name)
}

/// One boot, decoded: what was set (a name and its meaning), the causes, and what could not be decoded.
#[derive(Default, Clone)]
struct Boot {
    set: Vec<(String, String)>,
    causes: Vec<&'static str>,
    undecoded: Vec<String>,
}

fn parse_value(s: &str) -> Result<u32, String> {
    let t = s.trim();
    let r = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) if !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()) => u64::from_str_radix(h, 16).ok(),
        Some(_) => None,
        None if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) => t.parse::<u64>().ok(),
        None => None,
    };
    r.and_then(|v| u32::try_from(v).ok()).ok_or_else(|| format!("\"{s}\" is not a register value: write 0x24000000 or a decimal number that fits in 32 bits"))
}

fn decode(c: &Chip, v: u32) -> Boot {
    let mut b = Boot::default();
    for bit in 0..32u8 {
        if v >> bit & 1 == 0 {
            continue;
        }
        match c.flags.iter().find(|f| f.0 == bit) {
            Some((_, name, meaning, causes)) => {
                b.set.push((name.to_string(), meaning.to_string()));
                b.causes.extend(*causes);
            }
            None if c.quiet.contains(&bit) => {}
            None => b.undecoded.push(format!("bit {bit} is set and is not a reset flag in the table of {}", c.name)),
        }
    }
    // The STM32F4 sets BORRSTF on a power-on too, so beside PORRSTF it says nothing about a brown-out.
    if c.name == "stm32f4" && v >> 25 & 1 == 1 && v >> 27 & 1 == 1 {
        b.causes.retain(|x| *x != "brown-out");
        for s in b.set.iter_mut().filter(|s| s.0 == "BORRSTF") {
            s.1 = "set by every power-on too, so with PORRSTF it is not counted as a brown-out".into();
        }
    }
    if b.set.is_empty() && b.undecoded.is_empty() {
        match c.none {
            Some((m, causes)) => {
                b.set.push(("(no flag)".to_string(), m.to_string()));
                b.causes.extend(causes);
            }
            None => b.undecoded.push(format!("no reset flag is set in {}: the flags were cleared before they were read, or this is not the register", c.register)),
        }
    }
    b
}

fn esp(code: u32) -> Boot {
    let mut b = Boot::default();
    match ESP32.iter().find(|e| e.0 == code) {
        Some((_, name, cause)) => {
            b.set.push((name.to_string(), format!("reset code 0x{code:x}")));
            b.causes.push(*cause);
        }
        None => b.undecoded.push(format!("the ESP32 reset code 0x{code:x} is not in the table")),
    }
    b
}

fn hex_after(line: &str, key: &str) -> Option<Result<u32, ()>> {
    let at = line.to_ascii_lowercase().find(&key.to_ascii_lowercase())?;
    let rest = line[at + key.len()..].trim_start();
    let rest = rest.strip_prefix('=').or_else(|| rest.strip_prefix(':'))?.trim_start();
    let h = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X"))?;
    let digits: String = h.chars().take_while(char::is_ascii_hexdigit).collect();
    Some(u32::from_str_radix(&digits, 16).map_err(|_| ()))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["chip", "value", "log", "fail-on"], &["json"], USAGE)?;
    if !o.pos.is_empty() {
        return Err(format!("{} is not an option\n\n{USAGE}", o.pos[0]));
    }
    let chip_name = o.need("chip", USAGE)?.to_lowercase();
    let (value, log) = (o.one("value")?, o.one("log")?);
    if value.is_some() == log.is_some() {
        return Err(format!("give --value or --log, one of the two\n\n{USAGE}"));
    }
    let mut fail: Vec<&str> = vec![];
    if let Some(f) = o.one("fail-on")? {
        for w in f.split(',').map(str::trim) {
            let Some(c) = CAUSES.iter().find(|c| **c == w) else { return Err(format!("--fail-on: \"{w}\" is not a cause ({})", CAUSES.join(", "))) };
            fail.push(c);
        }
    }
    let known = chip(&chip_name);
    let is_esp = chip_name == "esp32";
    let json = o.flag("json");
    let mut text = String::new();
    let (mut code, mut notes): (i32, Vec<String>) = (0, vec![]);
    let mut js = json!({"chip": chip_name});
    if known.is_none() && !is_esp {
        notes.push(format!("the chip \"{chip_name}\" is not in the table (stm32f4, stm32l4, nrf52832, nrf52840, esp32): nothing is guessed"));
        code = 5;
    }
    let register = known.map_or("reset code", |c| c.register);
    if known.is_some() || is_esp {
        if let Some(v) = value {
            let n = parse_value(v)?;
            let b = if let Some(c) = known { decode(c, n) } else { esp(n) };
            text += &format!("Reset cause, {chip_name}, {register} = 0x{n:08x}\n");
            for (name, meaning) in &b.set {
                text += &format!("  {name}: {meaning}\n");
            }
            if b.set.len() > 1 {
                text += "  Several flags are set: a power-on sets more than one, and a flag stays set until it is cleared, so an older reset may be in there. None was picked.\n";
            }
            for u in &b.undecoded {
                text += &format!("  Not checked: {u}\n");
            }
            let hit: Vec<&&str> = fail.iter().filter(|f| b.causes.contains(*f)).collect();
            if !hit.is_empty() {
                text += &format!("  FAIL: {} must not happen\n", hit.iter().map(|h| h.to_string()).collect::<Vec<_>>().join(", "));
                code = 3;
            } else if !b.undecoded.is_empty() {
                code = 5;
            }
            if is_esp && b.causes.contains(&"software") {
                let caveat = "A software reset can hide a brown-out or a watchdog: ESP-IDF prints those as a text line and then restarts. Give the boot log with --log to have the line read.";
                text += &format!("  {caveat}\n");
                js["caveat"] = json!(caveat);
            }
            js["register"] = json!(register);
            js["value"] = json!(n);
            js["flags"] = json!(b.set.iter().map(|(n, m)| json!({"flag": n, "meaning": m})).collect::<Vec<_>>());
            js["causes"] = json!(b.causes);
            js["not_checked"] = json!(b.undecoded);
        } else if let Some(path) = log {
            let name = field::name_of(path);
            let body = field::read_text(path)?;
            let (mut boots, mut bad): (usize, Vec<String>) = (0, vec![]);
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            let mut hits: BTreeMap<&str, usize> = BTreeMap::new();
            // Causes printed since the last reset line, and how many resets had each one before them.
            let mut pending: BTreeSet<&str> = BTreeSet::new();
            let mut printed: BTreeMap<&str, usize> = BTreeMap::new();
            for (i, line) in body.lines().enumerate() {
                let n = i + 1;
                if is_esp {
                    pending.extend(ESP32_PRINTED.iter().filter(|p| line.contains(p.0)).map(|p| p.1));
                }
                let b = if is_esp {
                    let Some(at) = line.find("rst:0x") else { continue };
                    let rest = &line[at + 6..];
                    let digits: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
                    let printed = rest[digits.len()..].trim_start().strip_prefix('(').and_then(|r| r.split_once(')')).map(|(nm, _)| nm.trim().to_string());
                    match (u32::from_str_radix(&digits, 16), printed) {
                        (Ok(code), Some(nm)) => match ESP32.iter().find(|e| e.0 == code) {
                            Some((_, tn, cause)) if *tn == nm => Boot { set: vec![(nm, String::new())], causes: vec![*cause], undecoded: vec![] },
                            Some((_, tn, _)) => Boot { undecoded: vec![format!("line {n}: the log says rst:0x{code:x} ({nm}), the table says {tn}")], ..Boot::default() },
                            None => Boot { undecoded: vec![format!("line {n}: the reset code 0x{code:x} ({nm}) is not in the table")], ..Boot::default() },
                        },
                        _ => Boot { undecoded: vec![format!("line {n}: rst:0x has no code and name that can be read")], ..Boot::default() },
                    }
                } else if let Some(c) = known {
                    match hex_after(line, c.register) {
                        None if line.to_ascii_lowercase().contains(&c.register.to_ascii_lowercase()) => Boot { undecoded: vec![format!("line {n}: {} is named and no value follows it as = or : and 0x...", c.register)], ..Boot::default() },
                        None => continue,
                        Some(Err(())) => Boot { undecoded: vec![format!("line {n}: the value of {} does not fit in 32 bits", c.register)], ..Boot::default() },
                        Some(Ok(v)) => {
                            let mut b = decode(c, v);
                            b.undecoded = b.undecoded.into_iter().map(|u| format!("line {n}: {u}")).collect();
                            b
                        }
                    }
                } else {
                    continue;
                };
                boots += 1;
                for (nm, _) in &b.set {
                    *counts.entry(nm.clone()).or_default() += 1;
                }
                let mut seen: Vec<&str> = b.causes.clone();
                for c in std::mem::take(&mut pending) {
                    *printed.entry(c).or_default() += 1;
                    seen.push(c);
                }
                seen.sort_unstable();
                seen.dedup();
                for c in seen.into_iter().filter(|c| fail.contains(c)) {
                    *hits.entry(c).or_default() += 1;
                }
                bad.extend(b.undecoded);
            }
            text += &format!("Reset causes in {name}, {chip_name}: {boots} boot{} found\n", if boots == 1 { "" } else { "s" });
            let mut sorted: Vec<(&String, &usize)> = counts.iter().collect();
            sorted.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            for (nm, k) in &sorted {
                text += &format!("  {nm}: {k}\n");
            }
            for (c, k) in &printed {
                text += &format!("  {c}: printed by the firmware before {k} reset{}\n", if *k == 1 { "" } else { "s" });
            }
            for c in &pending {
                text += &format!("  {c}: printed by the firmware after the last reset line\n");
            }
            for u in &bad {
                text += &format!("  Not checked: {u}\n");
            }
            if boots == 0 {
                notes.push(format!("no reset line was found in {name}: a line with {} = 0x... (or rst:0x1 (POWERON_RESET) for the ESP32) is needed", if is_esp { "rst:0x" } else { register }));
            }
            for (c, k) in &hits {
                text += &format!("  FAIL: {c} happened in {k} of {boots} boots\n");
            }
            for &c in pending.iter().filter(|c| fail.contains(*c)) {
                text += &format!("  FAIL: {c} is printed after the last reset line\n");
                *hits.entry(c).or_default() += 1;
            }
            code = if !hits.is_empty() { 3 } else if boots == 0 || !bad.is_empty() { 5 } else { 0 };
            js["boots"] = json!(boots);
            js["counts"] = json!(counts);
            js["fail_on_hits"] = json!(hits);
            js["printed_before_reset"] = json!(printed);
            js["printed_after_last_reset"] = json!(pending);
            js["not_checked"] = json!(bad);
        }
    }
    for n in &notes {
        text += &format!("Not checked: {n}\n");
    }
    let result = match code {
        0 => "Decoded.",
        3 => "FAILED: a cause that must not happen did.",
        _ => "Not checked: at least one reset could not be decoded.",
    };
    text += &format!("{result}\n");
    if json {
        js["exit"] = json!(code);
        js["result"] = json!(result);
        js["notes"] = json!(notes);
        return Ok((format!("{js:#}\n"), code));
    }
    Ok((text, code))
}

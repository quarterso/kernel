//! `kernel-cli init-code BOARD.txt|PROJECT.ioc --out FOLDER` (row 21): the code that sets the clocks and the pins of an
//! STM32F4, from the project of STM32CubeMX (`init_ioc`) or from a small list, made again as often as that changes, without the
//! loss of what a person wrote into it.
//!
//! ```text
//! clock hse=8MHz pllm=4 plln=168 pllp=4 pllq=7 ahb=1 apb1=2 apb2=1 latency=2
//! limit sysclk=84MHz apb1=42MHz apb2=84MHz
//! pin PA5  output LED
//! pin PC13 input  BUTTON pull=up
//! pin PA2  af7    USART2_TX
//! pin PB9  af4    I2C1_SDA  type=open-drain pull=up speed=high
//! pin PA0  analog POT
//! ```
//!
//! `board_init.c` and `board_init.h` come out. They write the registers themselves (reference manuals RM0090 and RM0368: RCC,
//! FLASH, PWR and GPIO), so they need no library of the maker. The limits and the wait states of the flash are typed from the
//! data sheet, since they are not the same for every part; a clock over a limit is refused.
//!
//! The person's own code stands between `USER CODE BEGIN name` and `USER CODE END name` and is carried over byte for byte. The
//! head of each file has a sum over everything else: when somebody changed that by hand, nothing is written, and it is said.
//!
//! Exit 0 written or up to date, 3 the files were changed outside of the sections, or a limit is broken, 2 bad input.

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::field;

pub const USAGE: &str = "kernel-cli init-code BOARD.txt|PROJECT.ioc --out FOLDER [--af PB3=9 ...] [--print]\n\n  PROJECT.ioc is of STM32CubeMX, for an STM32F401, F405, F407, F415 or F417: its clocks and pins are taken. --af gives an alternate function that is not known here.\n  BOARD.txt has these lines:\n  clock hse=8MHz (or hsi) pllm=2..63 plln=50..432 pllp=2|4|6|8 pllq=2..15 ahb=1..512 apb1=1..16 apb2=1..16 latency=0..15 [vos=1..3]\n  limit sysclk=84MHz apb1=42MHz apb2=84MHz   (from the data sheet of the part)\n  pin   PA5 output|input|analog|af0..af15 NAME [pull=up|down] [type=open-drain] [speed=medium|high|very-high] [start=1]\n\nThe code of your own goes between USER CODE BEGIN and USER CODE END, and is kept.\n\nExit 0 written or up to date, 3 the files were changed elsewhere by hand or a limit is broken (nothing is written), 2 bad input.";

const SUM: &str = " * Sum of the made part: ";
const BEGIN: &str = "/* USER CODE BEGIN ";
const END: &str = "/* USER CODE END ";

/// What the dividers of the AHB and of an APB can be, and what a crystal can have, in millihertz.
pub(crate) const AHB: [u32; 9] = [1, 2, 4, 8, 16, 64, 128, 256, 512];
pub(crate) const APB: [u32; 5] = [1, 2, 4, 8, 16];
pub(crate) const CRYSTAL: std::ops::RangeInclusive<i128> = 4_000_000_000..=26_000_000_000;

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

struct Clock {
    /// Millihertz of the crystal. None: the oscillator of the chip, 16 MHz.
    hse: Option<i128>,
    m: u32,
    n: u32,
    p: u32,
    q: u32,
    ahb: u32,
    apb1: u32,
    apb2: u32,
    latency: u32,
    vos: Option<u32>,
}

struct Pin {
    port: u8,
    bit: u32,
    name: String,
    /// The value of MODER: 0 input, 1 output, 2 alternate function, 3 analog.
    mode: u32,
    af: u32,
    pull: u32,
    open_drain: bool,
    speed: u32,
    start: u32,
}

#[derive(Default)]
struct Board {
    clock: Option<Clock>,
    limits: Option<[i128; 3]>,
    pins: Vec<Pin>,
}

/// `key=value` words. A key that is not known, or stands twice, is refused.
fn pairs<'a>(words: &[&'a str], known: &[&str]) -> Result<BTreeMap<&'a str, &'a str>, String> {
    let mut out = BTreeMap::new();
    for w in words {
        let (k, v) = w.split_once('=').unwrap_or((*w, ""));
        if !known.contains(&k) {
            return Err(format!("{w} is not known here"));
        }
        if out.insert(k, v).is_some() {
            return Err(format!("{k} is there twice"));
        }
    }
    Ok(out)
}

fn clock(words: &[&str]) -> Result<Clock, String> {
    let v = pairs(words, &["hse", "hsi", "pllm", "plln", "pllp", "pllq", "ahb", "apb1", "apb2", "latency", "vos"])?;
    let number = |k: &str, ok: &dyn Fn(u32) -> bool| v.get(k).ok_or_else(|| format!("clock needs {k}")).and_then(|t| t.parse::<u32>().ok().filter(|n| ok(*n)).ok_or_else(|| format!("{k}={t} is not a value that it can have")));
    let hse = match (v.get("hse"), v.contains_key("hsi")) {
        (Some(f), false) => Some(field::freq(f)?),
        (None, true) => None,
        _ => return Err("clock needs hse=FREQUENCY or hsi, one of them".into()),
    };
    if hse.is_some_and(|f| !CRYSTAL.contains(&f)) {
        return Err("a crystal has 4 to 26 MHz".into());
    }
    let apb = |n: u32| APB.contains(&n);
    Ok(Clock {
        hse,
        m: number("pllm", &|n| (2..=63).contains(&n))?,
        n: number("plln", &|n| (50..=432).contains(&n))?,
        p: number("pllp", &|n| [2, 4, 6, 8].contains(&n))?,
        q: number("pllq", &|n| (2..=15).contains(&n))?,
        ahb: number("ahb", &|n| AHB.contains(&n))?,
        apb1: number("apb1", &apb)?,
        apb2: number("apb2", &apb)?,
        latency: number("latency", &|n| n <= 15)?,
        vos: if v.contains_key("vos") { Some(number("vos", &|n| (1..=3).contains(&n))?) } else { None },
    })
}

fn pin(words: &[&str]) -> Result<Pin, String> {
    let [at, kind, name, ref more @ ..] = words[..] else { return Err("write pin PA5 output NAME".into()) };
    let (port, bit) = at.strip_prefix('P').and_then(|r| Some((r.bytes().next()?, r.get(1..)?.parse::<u32>().ok()?))).filter(|(p, b)| (b'A'..=b'I').contains(p) && *b < 16).ok_or_else(|| format!("{at} is no pin (PA0 to PI15)"))?;
    let good = name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !good {
        return Err(format!("{name}: a name has capital letters, digits and _"));
    }
    // A pin that is taken from the debugger can lock everybody out of the board.
    if (port, bit) == (b'A', 13) || (port, bit) == (b'A', 14) {
        return Err(format!("{at} is a pin of the debugger (SWD): it is left as it is"));
    }
    let (mode, af) = match kind {
        "input" => (0, 0),
        "output" => (1, 0),
        "analog" => (3, 0),
        k => (2, k.strip_prefix("af").and_then(|n| n.parse::<u32>().ok()).filter(|n| *n < 16).ok_or_else(|| format!("{k}: input, output, analog or af0 to af15"))?),
    };
    let v = pairs(more, &["pull", "type", "speed", "start"])?;
    let choice = |k: &str, all: &[(&str, u32)]| v.get(k).map_or(Ok(0), |t| all.iter().find(|a| a.0 == *t).map(|a| a.1).ok_or_else(|| format!("{k}={t} is not known")));
    let out = Pin {
        port,
        bit,
        name: name.to_string(),
        mode,
        af,
        pull: choice("pull", &[("none", 0), ("up", 1), ("down", 2)])?,
        open_drain: choice("type", &[("push-pull", 0), ("open-drain", 1)])? == 1,
        speed: choice("speed", &[("low", 0), ("medium", 1), ("high", 2), ("very-high", 3)])?,
        start: choice("start", &[("0", 0), ("1", 1)])?,
    };
    if mode == 3 && out.pull != 0 {
        return Err(format!("{at}: an analog pin has no pull"));
    }
    if v.contains_key("start") && mode != 1 || (v.contains_key("type") || v.contains_key("speed")) && !matches!(mode, 1 | 2) {
        return Err(format!("{at}: start is for an output, type and speed are for an output or a function"));
    }
    Ok(out)
}

fn read(text: &str, name: &str) -> Result<Board, String> {
    let mut b = Board::default();
    for (n, l) in text.lines().enumerate() {
        let bad = |why: String| format!("{name}: line {}: {why}", n + 1);
        let words: Vec<&str> = l.split('#').next().unwrap_or_default().split_whitespace().collect();
        match words.split_first() {
            None => {}
            Some((&"clock", r)) if b.clock.is_none() => b.clock = Some(clock(r).map_err(bad)?),
            Some((&"limit", r)) if b.limits.is_none() => {
                let v = pairs(r, &["sysclk", "apb1", "apb2"]).map_err(bad)?;
                let f = |k: &str| v.get(k).ok_or_else(|| bad(format!("limit needs {k}"))).and_then(|t| field::freq(t).map_err(bad));
                b.limits = Some([f("sysclk")?, f("apb1")?, f("apb2")?]);
            }
            Some((&"pin", r)) => {
                let p = pin(r).map_err(bad)?;
                if let Some(o) = b.pins.iter().find(|o| (o.port, o.bit) == (p.port, p.bit) || o.name == p.name) {
                    return Err(bad(format!("P{}{} {} is there already", o.port as char, o.bit, o.name)));
                }
                b.pins.push(p);
            }
            Some((w, _)) => return Err(bad(format!("{w}: write clock, limit (each once) or pin"))),
        }
    }
    Ok(b)
}

/// What a clock line breaks, for the window that sets the clocks (`pin_config`). `most` is sysclk, APB1 and APB2 in MHz.
pub(crate) fn broken(line: &str, most: [u32; 3]) -> Result<Vec<String>, String> {
    Ok(rates(&clock(&line.split_whitespace().collect::<Vec<_>>())?, &most.map(|m| i128::from(m) * 1_000_000_000)).2)
}

/// The frequencies that come out, and the limits that are broken.
fn rates(c: &Clock, limits: &[i128; 3]) -> ([i128; 3], i128, Vec<String>) {
    let source = c.hse.unwrap_or(16_000_000_000);
    let input = source / i128::from(c.m);
    let vco = source * i128::from(c.n) / i128::from(c.m);
    let sys = vco / i128::from(c.p);
    let ahb = sys / i128::from(c.ahb);
    let out = [sys, ahb / i128::from(c.apb1), ahb / i128::from(c.apb2)];
    let mut bad = vec![];
    if !(1_000_000_000..=2_000_000_000).contains(&input) {
        bad.push(format!("the PLL gets {}, and needs 1 to 2 MHz: change pllm", field::show_mhz(input)));
    }
    // "Main PLL characteristics" of the datasheets: 100 to 432 MHz for the STM32F405 and F407 (DS8626 Rev 12), 192 to 432 MHz for
    // the STM32F401 (DS9716 Rev 11, DS10086 Rev 5), the one that stops at 84 MHz. A list does not name its chip, so its limit counts.
    let (low, chip) = if limits[0] <= 84_000_000_000 { (192, "a chip of at most 84 MHz (STM32F401)") } else { (100, "it") };
    if !(low * 1_000_000_000..=432_000_000_000).contains(&vco) {
        bad.push(format!("the PLL runs at {}, and {chip} needs {low} to 432 MHz: change plln", field::show_mhz(vco)));
    }
    // The same tables: at least 24 MHz come out of it.
    if sys < 24_000_000_000 {
        bad.push(format!("the PLL gives {}, and gives at least 24 MHz in its datasheet: change pllp, and divide with ahb", field::show_mhz(sys)));
    }
    for (name, v, most) in [("sysclk", out[0], limits[0]), ("apb1", out[1], limits[1]), ("apb2", out[2], limits[2])] {
        if v > most {
            bad.push(format!("{name} is {}, at most {} is allowed", field::show_mhz(v), field::show_mhz(most)));
        }
    }
    if sys > 168_000_000_000 {
        bad.push(format!("sysclk is {}: over 168 MHz the chip needs its over-drive, which this code does not switch on", field::show_mhz(sys)));
    }
    // The fewest wait states that any STM32F4 allows at 2.7 to 3.6 V (the tables of RM0090, RM0368, RM0383 and RM0390).
    let need = [30, 64, 90, 120, 150].iter().filter(|m| ahb > **m * 1_000_000_000).count() as u32;
    if c.latency < need {
        bad.push(format!("latency={} is too few wait states for {}: no STM32F4 reads its flash with fewer than {need}", c.latency, field::show_mhz(ahb)));
    }
    (out, vco / i128::from(c.q), bad)
}

/// A section for the person, with what stood in it before.
fn section(name: &str, kept: &BTreeMap<String, String>, indent: &str) -> String {
    format!("{indent}{BEGIN}{name} */\n{}{indent}{END}{name} */\n", kept.get(name).map_or("", String::as_str))
}

/// The bits of a register for a divider of the AHB (4 bits) or an APB (3 bits).
fn divider(n: u32, apb: bool) -> u32 {
    match n {
        1 => 0,
        n if apb => 3 + n.trailing_zeros(),
        // 32 is left out by the chip.
        n if n >= 64 => 6 + n.trailing_zeros(),
        n => 7 + n.trailing_zeros(),
    }
}

fn header(b: &Board, from: &str, kept: &BTreeMap<String, String>) -> String {
    let mut t = format!("/* The clocks and pins of the board. Made by kernel-cli init-code from {from}.\n * Your own code goes between USER CODE BEGIN and USER CODE END. Everything else is made again.\n{SUM}\n */\n#ifndef BOARD_INIT_H\n#define BOARD_INIT_H\n\n#include <stdint.h>\n\n");
    let mut pins: Vec<&Pin> = b.pins.iter().collect();
    pins.sort_by_key(|p| (p.port, p.bit));
    for p in pins {
        let _ = write!(t, "#define {0}_PORT 0x{1:08X}u /* GPIO{2} */\n#define {0}_PIN {3}u\n", p.name, 0x4002_0000 + 0x400 * u32::from(p.port - b'A'), p.port as char, p.bit);
    }
    t += "\n/* 0: done. 1: the crystal does not run. 2: the PLL does not run. 3: the core did not change its clock. */\nint board_clock_init(void);\nvoid board_pins_init(void);\n\n";
    t += &section("header", kept, "");
    t += "\n#endif\n";
    t
}

fn source(b: &Board, c: &Clock, rates: &[i128; 3], from: &str, kept: &BTreeMap<String, String>) -> String {
    let mut t = format!("/* The clocks and pins of the board. Made by kernel-cli init-code from {from}.\n * Your own code goes between USER CODE BEGIN and USER CODE END. Everything else is made again.\n{SUM}\n */\n#include \"board_init.h\"\n\n");
    t += &section("includes", kept, "");
    t += "\n#ifndef BOARD_REG\n#define BOARD_REG(a) (*(volatile uint32_t *)(uintptr_t)(a))\n#endif\n#define RCC_CR BOARD_REG(0x40023800u)\n#define RCC_PLLCFGR BOARD_REG(0x40023804u)\n#define RCC_CFGR BOARD_REG(0x40023808u)\n#define RCC_AHB1ENR BOARD_REG(0x40023830u)\n#define RCC_APB1ENR BOARD_REG(0x40023840u)\n#define PWR_CR BOARD_REG(0x40007000u)\n#define FLASH_ACR BOARD_REG(0x40023C00u)\n\n";
    t += "/* Waits until all bits of the mask have the value. 0: they never did. */\n#define BOARD_WAIT(reg, mask, value, ok) do { uint32_t n_ = 1000000u; (ok) = 0; while (n_--) { if (((reg) & (mask)) == (value)) { (ok) = 1; break; } } } while (0)\n\n";
    let _ = write!(t, "/* sysclk {}, APB1 {}, APB2 {} */\nint board_clock_init(void)\n{{\n    int ok;\n", field::show_mhz(rates[0]), field::show_mhz(rates[1]), field::show_mhz(rates[2]));
    t += &section("clock begin", kept, "    ");
    // From the oscillator of the chip, so that the PLL can be set while nothing runs from it.
    t += "    RCC_CR |= 1u << 0; /* HSION */\n    BOARD_WAIT(RCC_CR, 1u << 1, 1u << 1, ok);\n    if (!ok) return 3;\n    RCC_CFGR &= ~3u; /* SW: HSI */\n    BOARD_WAIT(RCC_CFGR, 3u << 2, 0u, ok);\n    if (!ok) return 3;\n    RCC_CR &= ~(1u << 24); /* PLLON */\n    BOARD_WAIT(RCC_CR, 1u << 25, 0u, ok);\n    if (!ok) return 2;\n";
    if c.hse.is_some() {
        t += "    RCC_CR |= 1u << 16; /* HSEON */\n    BOARD_WAIT(RCC_CR, 1u << 17, 1u << 17, ok);\n    if (!ok) return 1;\n";
    }
    if let Some(v) = c.vos {
        let _ = write!(t, "    RCC_APB1ENR |= 1u << 28; /* PWREN */\n    (void)RCC_APB1ENR;\n    PWR_CR = (PWR_CR & ~(3u << 14)) | {v}u << 14; /* VOS */\n");
    }
    let pll = c.m | c.n << 6 | (c.p / 2 - 1) << 16 | u32::from(c.hse.is_some()) << 22 | c.q << 24;
    let _ = write!(t, "    /* M {}, N {}, P {}, Q {}, from the {} */\n    RCC_PLLCFGR = (RCC_PLLCFGR & 0x{:08X}u) | 0x{pll:08X}u;\n", c.m, c.n, c.p, c.q, if c.hse.is_some() { "crystal" } else { "oscillator of the chip" }, !(0x3f | 0x1ff << 6 | 3 << 16 | 1 << 22 | 0xf << 24u32));
    t += "    RCC_CR |= 1u << 24; /* PLLON */\n    BOARD_WAIT(RCC_CR, 1u << 25, 1u << 25, ok);\n    if (!ok) return 2;\n";
    // The flash waits before the core is fast, and it says that it has taken it.
    let _ = write!(t, "    FLASH_ACR = (FLASH_ACR & ~15u) | {0}u; /* wait states */\n    BOARD_WAIT(FLASH_ACR, 15u, {0}u, ok);\n    if (!ok) return 3;\n    FLASH_ACR |= 7u << 8; /* prefetch and caches */\n", c.latency);
    let _ = write!(t, "    RCC_CFGR = (RCC_CFGR & ~(15u << 4 | 7u << 10 | 7u << 13)) | {}u << 4 | {}u << 10 | {}u << 13; /* AHB / {}, APB1 / {}, APB2 / {} */\n", divider(c.ahb, false), divider(c.apb1, true), divider(c.apb2, true), c.ahb, c.apb1, c.apb2);
    t += "    RCC_CFGR |= 2u; /* SW: PLL */\n    BOARD_WAIT(RCC_CFGR, 3u << 2, 2u << 2, ok);\n    if (!ok) return 3;\n";
    t += &section("clock end", kept, "    ");
    t += "    return 0;\n}\n\nvoid board_pins_init(void)\n{\n";
    t += &section("pins begin", kept, "    ");
    let ports = b.pins.iter().fold(0u32, |a, p| a | 1 << (p.port - b'A'));
    if ports != 0 {
        let _ = write!(t, "    RCC_AHB1ENR |= 0x{ports:X}u;\n    (void)RCC_AHB1ENR; /* two cycles until the ports answer */\n");
    }
    for p in &b.pins {
        let reg = |off: u32| format!("BOARD_REG(0x{:08X}u)", 0x4002_0000 + 0x400 * u32::from(p.port - b'A') + off);
        let two = |off: u32, v: u32| format!("    {0} = ({0} & ~(3u << {1})) | {v}u << {1};\n", reg(off), 2 * p.bit);
        let _ = writeln!(t, "    /* P{}{} {} */", p.port as char, p.bit, p.name);
        if p.mode == 1 {
            // The level first, so that the pin does not jump when it becomes an output.
            let _ = writeln!(t, "    {} = 1u << {};", reg(0x18), if p.start == 1 { p.bit } else { p.bit + 16 });
        }
        if matches!(p.mode, 1 | 2) {
            let _ = writeln!(t, "    {0} = ({0} & ~(1u << {1})) | {2}u << {1};", reg(4), p.bit, u32::from(p.open_drain));
            t += &two(8, p.speed);
        }
        t += &two(0xc, p.pull);
        if p.mode == 2 {
            let _ = writeln!(t, "    {0} = ({0} & ~(15u << {1})) | {2}u << {1};", reg(if p.bit < 8 { 0x20 } else { 0x24 }), 4 * (p.bit % 8), p.af);
        }
        t += &two(0, p.mode);
    }
    t += &section("pins end", kept, "    ");
    t += "}\n\n";
    t += &section("functions", kept, "");
    t
}

/// Takes a file apart: what stands in the sections, and everything else. An error says what is wrong with the marks.
fn apart(text: &str) -> Result<(BTreeMap<String, String>, String), String> {
    let (mut kept, mut rest) = (BTreeMap::new(), String::new());
    let mut open: Option<(String, String)> = None;
    for l in text.split_inclusive('\n') {
        let mark = |m: &str| l.trim().strip_prefix(m).and_then(|r| r.strip_suffix(" */")).map(String::from);
        open = match (open.take(), mark(BEGIN), mark(END)) {
            (None, Some(name), _) => {
                rest += l;
                if kept.contains_key(&name) {
                    return Err(format!("the section \"{name}\" is there twice"));
                }
                Some((name, String::new()))
            }
            (Some((name, body)), None, Some(end)) if name == end => {
                kept.insert(name, body);
                rest += l;
                None
            }
            (Some((name, _)), Some(_), _) | (Some((name, _)), _, Some(_)) => return Err(format!("the section \"{name}\" has no end of its own")),
            (Some((name, mut body)), None, None) => {
                body += l;
                Some((name, body))
            }
            (None, None, _) => {
                rest += l;
                None
            }
        };
    }
    match open {
        Some((name, _)) => Err(format!("the section \"{name}\" has no end")),
        None => Ok((kept, rest)),
    }
}

/// The sum over the part that is made: without the sections, and without the line of the sum itself.
fn sum(rest: &str) -> String {
    let t: String = rest.split_inclusive('\n').filter(|l| !l.starts_with(SUM)).collect();
    Sha256::digest(t.as_bytes()).iter().take(16).map(|x| format!("{x:02x}")).collect()
}

/// What a person wrote into a file from before. An error: it was changed elsewhere, and what was made then is not known any more.
fn kept(path: &Path) -> Result<Option<(String, BTreeMap<String, String>)>, String> {
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8(b).map_err(|_| "it is not text".to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let said = text.lines().find_map(|l| l.strip_prefix(SUM)).ok_or("it was not made by init-code, or its head is gone")?.trim().to_string();
    let (sections, rest) = apart(&text)?;
    if sum(&rest) != said {
        return Err("it was changed outside of the USER CODE sections. Move that change into a section, or into a file of your own".into());
    }
    Ok(Some((text, sections)))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["out", "af"], &["print"], USAGE)?;
    let path = &o.files(1, USAGE)?[0];
    let name = field::name_of(path);
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return Err(format!("{name}: the name goes into a remark in C, so it may have only letters, digits, ., _ and -"));
    }
    let text = field::read_text(path)?;
    let (board, notes) = if name.to_lowercase().ends_with(".ioc") {
        let (list, notes) = crate::init_ioc::list(&text, &o.many("af")).map_err(|e| format!("{name}: {e}"))?;
        (read(&list, &format!("{name}, as a list"))?, notes)
    } else if o.many("af").is_empty() {
        (read(&text, &name)?, vec![])
    } else {
        return Err("--af is for an .ioc: a list has the function in its pin line".into());
    };
    let clock = board.clock.as_ref().ok_or_else(|| format!("{name} has no line clock"))?;
    let limits = board.limits.as_ref().ok_or_else(|| format!("{name} has no line limit: the most that the part may run at, from its data sheet"))?;
    let (rates, usb, bad) = rates(clock, limits);
    let mut t = format!("sysclk {}, APB1 {}, APB2 {}, the output Q of the PLL {}{}\n{} pins\n", field::show_mhz(rates[0]), field::show_mhz(rates[1]), field::show_mhz(rates[2]), field::show_mhz(usb), if usb == 48_000_000_000 { "" } else { " (USB needs 48 MHz)" }, board.pins.len());
    for n in &notes {
        t += &format!("Note: {n}\n");
    }
    if !bad.is_empty() {
        for b in &bad {
            t += &format!("FAIL        {b}\n");
        }
        return Ok((format!("{t}Nothing was written\n"), 3));
    }
    let out = Path::new(o.need("out", USAGE)?);
    let files = ["board_init.h", "board_init.c"];
    let mut made = vec![];
    for f in files {
        let old = match kept(&out.join(f)) {
            Ok(k) => k,
            Err(e) => return Ok((format!("{t}FAIL        {f}: {e}\nNothing was written\n"), 3)),
        };
        let none = BTreeMap::new();
        let sections = old.as_ref().map_or(&none, |k| &k.1);
        let text = if f.ends_with(".h") { header(&board, &name, sections) } else { source(&board, clock, &rates, &name, sections) };
        let (now, rest) = apart(&text)?;
        if let Some(lost) = sections.iter().find(|(k, v)| now.get(*k) != Some(*v)) {
            return Ok((format!("{t}FAIL        {f}: the section \"{}\" is not one of this file, and would be lost\nNothing was written\n", lost.0), 3));
        }
        let text = text.replacen(SUM, &format!("{SUM}{}", sum(&rest)), 1);
        let same = old.as_ref().is_some_and(|k| k.0 == text);
        made.push((f, text, same, sections.values().filter(|v| !v.trim().is_empty()).count()));
    }
    if o.flag("print") {
        return Ok((made.iter().map(|m| format!("--- {}\n{}", m.0, m.1)).collect(), 0));
    }
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    for (f, text, same, own) in &made {
        if !same {
            crate::sheet::replace(&out.join(f), text.as_bytes())?;
        }
        t += &format!("{f}: {}, {own} section(s) with code of your own kept\n", if *same { "up to date" } else { "written" });
    }
    Ok((t, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dividers_as_the_reference_manual_has_them() {
        // RM0090, RCC_CFGR: HPRE 1000 is /2, 1011 is /16, 1100 is /64, 1111 is /512; PPRE 100 is /2, 111 is /16.
        assert_eq!([1, 2, 16, 64, 512].map(|n| divider(n, false)), [0, 8, 11, 12, 15]);
        assert_eq!([1, 2, 4, 8, 16].map(|n| divider(n, true)), [0, 4, 5, 6, 7]);
    }

    #[test]
    fn a_file_is_taken_apart_and_marks_that_do_not_fit_are_refused() {
        let (kept, rest) = apart("a\n/* USER CODE BEGIN x */\nmine\n/* USER CODE END x */\nb\n").unwrap();
        assert_eq!((kept["x"].as_str(), rest.as_str()), ("mine\n", "a\n/* USER CODE BEGIN x */\n/* USER CODE END x */\nb\n"));
        for bad in ["/* USER CODE BEGIN x */\n", "/* USER CODE BEGIN x */\n/* USER CODE END y */\n", "/* USER CODE BEGIN x */\n/* USER CODE BEGIN y */\n"] {
            assert!(apart(bad).is_err(), "{bad}");
        }
    }
}

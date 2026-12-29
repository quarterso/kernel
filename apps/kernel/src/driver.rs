//! A peripheral driver from a datasheet (row 76): the register table and the start sequence are typed from the datasheet,
//! and the driver is written from them: `kernel-cli driver REGS.csv --name NAME --bus i2c|spi [--init INIT.csv] --out FOLDER`.
//!
//! REGS.csv: `register,address,bits,reset,access,field,field-bits,meaning`. `address` 0x.., `bits` the register's width, 8 or
//! 16 (16 is read high byte first), `reset` 0x.. or empty, `access` r, w or rw, `field-bits` `7:5` or `3`. A register has one
//! row for each field, with the same address, width, reset and access on each.
//! INIT.csv: `step,register,field,value,timeout-ms`: step `write` (a register, or one field of it), `expect` (read and hold
//! the value, for an ID), `wait-ms` (value is the time) or `poll` (until the field has the value, or the time-out).
//!
//! The driver reaches the hardware through three functions that the project gives (read, write, delay), so it builds with
//! any vendor's library and can be tested on the host. NAME.c and NAME.h go into a new folder: nothing is written over.
//! SPI: the address byte of a read has bit 7 set (`--spi-read-bit 0x00` when the chip does not want it).
//! `--order low-first` is for a chip that sends the low byte of a 16-bit register first.
//! READS.csv (`--reads`): `name,register,signed,shift,scale,offset,unit`, one row for each measured value. The driver gets
//! a function for each: the register, shifted right by `shift`, signed (two's complement) or not, times `scale` plus `offset`.
//! Registers of 8 or 16 bits with an address of one byte are written; a part with others is refused with its line.

use std::fmt::Write;
use std::path::Path;

use crate::field;
use crate::sheet;

pub const USAGE: &str = "kernel-cli driver REGS.csv --name NAME --bus i2c|spi [--spi-read-bit 0x80] [--order high-first|low-first] [--init INIT.csv] [--reads READS.csv] --out FOLDER\n\n  REGS.csv  register,address,bits,reset,access,field,field-bits,meaning\n  INIT.csv  step,register,field,value,timeout-ms (step: write, expect, wait-ms, poll)\n  READS.csv name,register,signed,shift,scale,offset,unit (signed: yes or no; value = raw * scale + offset)\n\nExit 0 written, 2 the tables are wrong (nothing is written).";

struct Reg {
    name: String,
    addr: u8,
    bits: u32,
    access: String,
    reset: Option<u32>,
    fields: Vec<(String, u32, u32, String)>,
}

fn hex(s: &str) -> Option<u32> {
    s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).map_or_else(|| s.parse().ok(), |h| u32::from_str_radix(h, 16).ok())
}

fn ident(s: &str) -> Result<String, String> {
    if s.is_empty() || !s.starts_with(|c: char| c.is_ascii_alphabetic()) || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!("\"{s}\" is not a name that C can have (letters, digits, _)"));
    }
    Ok(s.to_string())
}

fn registers(path: &str) -> Result<Vec<Reg>, String> {
    let t = sheet::read(path, &["register", "address", "bits", "reset", "access", "field", "field-bits", "meaning"], &[])?;
    let mut out: Vec<Reg> = vec![];
    for r in &t.rows {
        let g = |c: &str| t.get(r, c);
        let at = |m: String| format!("{}: line {}: {m}", t.name, r.line);
        let name = ident(g("register")).map_err(&at)?.to_uppercase();
        let addr = hex(g("address")).and_then(|a| u8::try_from(a).ok()).ok_or_else(|| at("the address is 0x00 to 0xFF".into()))?;
        let bits = match g("bits") {
            "8" => 8,
            "16" => 16,
            b => return Err(at(format!("the width is 8 or 16, not \"{b}\""))),
        };
        let access = g("access").to_string();
        if !["r", "w", "rw"].contains(&access.as_str()) {
            return Err(at(format!("the access is r, w or rw, not \"{access}\"")));
        }
        let reset = match g("reset") {
            "" => None,
            v => Some(hex(v).filter(|v| *v < 1 << bits).ok_or_else(|| at(format!("the reset value {v} does not fit {bits} bits")))?),
        };
        let i = match out.iter().position(|x| x.name == name) {
            Some(i) => {
                let x = &out[i];
                if (x.addr, x.bits, x.access.as_str(), x.reset) != (addr, bits, access.as_str(), reset) {
                    return Err(at(format!("{name} has another address, width, access or reset value than in its first line")));
                }
                i
            }
            None => {
                if let Some(x) = out.iter().find(|x| x.addr == addr) {
                    return Err(at(format!("{name} and {} have the same address", x.name)));
                }
                out.push(Reg { name: name.clone(), addr, bits, access, reset, fields: vec![] });
                out.len() - 1
            }
        };
        if g("field").is_empty() {
            continue;
        }
        let f = ident(g("field")).map_err(&at)?.to_uppercase();
        let fb = g("field-bits");
        let (hi, lo) = fb.split_once(':').unwrap_or((fb, fb));
        let (hi, lo) = (hi.parse::<u32>().ok(), lo.parse::<u32>().ok());
        let (Some(hi), Some(lo)) = (hi, lo) else { return Err(at(format!("the field bits \"{fb}\" are not 7:5 or 3"))) };
        if hi < lo || hi >= bits {
            return Err(at(format!("the field bits {fb} do not fit the {bits} bits of {name}")));
        }
        if let Some(o) = out[i].fields.iter().find(|x| x.0 == f || (lo <= x.1 && x.2 <= hi)) {
            return Err(at(format!("the field {f} overlaps or repeats {}", o.0)));
        }
        out[i].fields.push((f, hi, lo, g("meaning").to_string()));
    }
    Ok(out)
}

fn mask(hi: u32, lo: u32) -> u32 {
    ((1u32 << (hi - lo + 1)) - 1) << lo
}

fn sequence(path: &str, regs: &[Reg], up: &str, low: &str) -> Result<String, String> {
    let t = sheet::read(path, &["step", "register", "field", "value", "timeout-ms"], &[])?;
    let mut c = String::new();
    for (n, r) in t.rows.iter().enumerate() {
        let g = |x: &str| t.get(r, x);
        let at = |m: String| format!("{}: line {}: {m}", t.name, r.line);
        let step = n + 1;
        if g("step") == "wait-ms" {
            let ms = g("value").parse::<u32>().map_err(|_| at("wait-ms: value is the time in ms".into()))?;
            writeln!(c, "    bus->delay_ms(bus->ctx, {ms}u);").ok();
            continue;
        }
        let reg = regs.iter().find(|x| x.name.eq_ignore_ascii_case(g("register"))).ok_or_else(|| at(format!("there is no register {}", g("register"))))?;
        let field = match g("field") {
            "" => None,
            f => Some(reg.fields.iter().find(|x| x.0.eq_ignore_ascii_case(f)).ok_or_else(|| at(format!("{} has no field {f}", reg.name)))?),
        };
        let (m, shift) = field.map_or(((1u32 << reg.bits) - 1, 0), |f| (mask(f.1, f.2), f.2));
        let value = hex(g("value")).filter(|v| *v <= m >> shift).ok_or_else(|| at(format!("the value \"{}\" does not fit", g("value"))))?;
        let name = format!("{up}_REG_{}", reg.name);
        let want = |a: char| if reg.access.contains(a) { Ok(()) } else { Err(at(format!("{} cannot be {}", reg.name, if a == 'r' { "read" } else { "written" }))) };
        match g("step") {
            "write" => {
                want('w')?;
                if field.is_some() {
                    want('r')?;
                    writeln!(c, "    if ({low}_update(bus, {name}, 0x{m:X}u, 0x{:X}u) != 0) return {step};", value << shift).ok();
                } else {
                    writeln!(c, "    if ({low}_write(bus, {name}, 0x{value:X}u) != 0) return {step};").ok();
                }
            }
            "expect" => {
                want('r')?;
                writeln!(c, "    if ({low}_read(bus, {name}, &v) != 0 || (v & 0x{m:X}u) != 0x{:X}u) return {step};", value << shift).ok();
            }
            "poll" => {
                want('r')?;
                let ms = g("timeout-ms").parse::<u32>().ok().filter(|v| *v > 0).ok_or_else(|| at("poll needs a timeout-ms above 0".into()))?;
                writeln!(c, "    for (t = 0;; t++) {{\n        if ({low}_read(bus, {name}, &v) != 0) return {step};\n        if ((v & 0x{m:X}u) == 0x{:X}u) break;\n        if (t >= {ms}u) return {step};\n        bus->delay_ms(bus->ctx, 1u);\n    }}", value << shift).ok();
            }
            s => return Err(at(format!("the step \"{s}\" is not write, expect, wait-ms or poll"))),
        }
    }
    Ok(c)
}

/// A function for each measured value: its declarations, and its code.
fn readings(path: &str, regs: &[Reg], up: &str, low: &str) -> Result<(String, String), String> {
    let t = sheet::read(path, &["name", "register", "signed", "shift", "scale", "offset", "unit"], &[])?;
    let (mut h, mut c) = (String::new(), String::new());
    let mut seen: Vec<String> = vec![];
    for r in &t.rows {
        let g = |x: &str| t.get(r, x);
        let at = |m: String| format!("{}: line {}: {m}", t.name, r.line);
        let name = ident(g("name")).map_err(&at)?.to_lowercase();
        if seen.contains(&name) {
            return Err(at(format!("{name} is there twice")));
        }
        let reg = regs.iter().find(|x| x.name.eq_ignore_ascii_case(g("register"))).ok_or_else(|| at(format!("there is no register {}", g("register"))))?;
        if !reg.access.contains('r') {
            return Err(at(format!("{} cannot be read", reg.name)));
        }
        let shift = match g("shift") {
            "" => 0,
            s => s.parse::<u32>().ok().filter(|s| *s < reg.bits).ok_or_else(|| at(format!("the shift \"{s}\" is not 0 to {}", reg.bits - 1)))?,
        };
        let signed = match g("signed") {
            "yes" => true,
            "no" => false,
            s => return Err(at(format!("signed is yes or no, not \"{s}\""))),
        };
        let scale = field::float(g("scale")).map_err(&at)?;
        if scale == 0.0 {
            return Err(at("a scale of 0 makes every value the same".into()));
        }
        let offset = if g("offset").is_empty() { 0.0 } else { field::float(g("offset")).map_err(&at)? };
        // The driver counts in `float`: a number that is none there, or turns into 0, would give wrong values without a word.
        if !(scale as f32).is_finite() || scale as f32 == 0.0 || !(offset as f32).is_finite() {
            return Err(at("the scale or the offset is too large or too small for a float".into()));
        }
        // The bits below the value are cleared, so the division is exact also for a negative number.
        let keep = mask(reg.bits - 1, shift);
        let raw = match (signed, reg.bits) {
            (true, 16) => "(int16_t)v",
            (true, _) => "(int8_t)(uint8_t)v",
            (false, _) => "(int32_t)v",
        };
        let unit = g("unit").replace("*/", "* /");
        writeln!(h, "/* {name} in {unit}. 0 when done. */\nint {low}_get_{name}(const {low}_bus *bus, float *value);").ok();
        writeln!(c, "\nint {low}_get_{name}(const {low}_bus *bus, float *value)\n{{\n    uint16_t v;\n    int32_t raw;\n    if ({low}_read(bus, {up}_REG_{}, &v) != 0) return -1;\n    v = (uint16_t)(v & 0x{keep:X}u);\n    raw = {raw} / {};\n    *value = (float)raw * {scale:?}f + ({offset:?}f);\n    return 0;\n}}", reg.name, 1u32 << shift).ok();
        seen.push(name);
    }
    Ok((h, c))
}

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["name", "bus", "init", "reads", "order", "out", "spi-read-bit"], &[], USAGE)?;
    let regs = registers(&o.files(1, USAGE)?[0])?;
    let low = ident(o.need("name", USAGE)?)?.to_lowercase();
    let up = low.to_uppercase();
    let bus = o.need("bus", USAGE)?;
    if bus != "i2c" && bus != "spi" {
        return Err("--bus is i2c or spi".into());
    }
    let read_bit = match o.one("spi-read-bit")? {
        Some(v) => hex(v).filter(|v| *v <= 0xff).ok_or("--spi-read-bit is a byte")?,
        None if bus == "spi" => 0x80,
        None => 0,
    };
    if let Some(r) = regs.iter().find(|r| read_bit != 0 && u32::from(r.addr) & read_bit != 0) {
        return Err(format!("the address of {} has the read bit 0x{read_bit:02X} set: write the address without it", r.name));
    }
    let (high, low_byte) = match o.one("order")?.unwrap_or("high-first") {
        "high-first" => (0, 1),
        "low-first" => (1, 0),
        x => return Err(format!("--order is high-first or low-first, not {x}")),
    };
    let (first, second) = if high == 0 { ("(value >> 8)", "value") } else { ("value", "(value >> 8)") };
    let init = o.one("init")?.map(|p| sequence(p, &regs, &up, &low)).transpose()?;
    let reads = o.one("reads")?.map(|p| readings(p, &regs, &up, &low)).transpose()?;
    let mut h = format!("/* Written by Kernel from a register table. Check it against the datasheet. */\n#ifndef {up}_H\n#define {up}_H\n\n#include <stdint.h>\n\n/* The project gives these. read and write return 0 when the bytes went through. */\ntypedef struct {{\n    int (*read)(void *ctx, uint8_t reg, uint8_t *data, uint8_t n);\n    int (*write)(void *ctx, uint8_t reg, const uint8_t *data, uint8_t n);\n    void (*delay_ms)(void *ctx, uint32_t ms);\n    void *ctx;\n}} {low}_bus;\n\n");
    for r in &regs {
        writeln!(h, "#define {up}_REG_{} 0x{:02X}u", r.name, r.addr).ok();
        if let Some(v) = r.reset {
            writeln!(h, "#define {up}_{}_RESET 0x{v:X}u", r.name).ok();
        }
        for (f, hi, lo, meaning) in &r.fields {
            let note = meaning.replace("*/", "* /").replace(['\n', '\r'], " ");
            writeln!(h, "#define {up}_{}_{f}_MASK 0x{:X}u /* {note} */\n#define {up}_{}_{f}_SHIFT {lo}u", r.name, mask(*hi, *lo), r.name).ok();
        }
    }
    writeln!(h, "\nint {low}_read(const {low}_bus *bus, uint8_t reg, uint16_t *value);\nint {low}_write(const {low}_bus *bus, uint8_t reg, uint16_t value);\n/* Changes the bits of mask to those of bits. */\nint {low}_update(const {low}_bus *bus, uint8_t reg, uint16_t mask, uint16_t bits);").ok();
    if init.is_some() {
        writeln!(h, "/* The start sequence. 0 when done, else the number of the step that failed. */\nint {low}_init(const {low}_bus *bus);").ok();
    }
    if let Some((declared, _)) = &reads {
        h += declared;
    }
    h += "\n#endif\n";
    let wide: Vec<String> = regs.iter().filter(|r| r.bits == 16).map(|r| format!("reg == {up}_REG_{}", r.name)).collect();
    let width = if wide.is_empty() { "    (void)reg;\n    return 1u;\n".to_string() } else { format!("    return ({}) ? 2u : 1u;\n", wide.join(" || ")) };
    let mut c = format!(
        "#include \"{low}.h\"\n\nstatic uint8_t {low}_width(uint8_t reg)\n{{\n{width}}}\n\nint {low}_read(const {low}_bus *bus, uint8_t reg, uint16_t *value)\n{{\n    uint8_t b[2] = {{0u, 0u}};\n    uint8_t n = {low}_width(reg);\n    if (bus->read(bus->ctx, (uint8_t)(reg | 0x{read_bit:02X}u), b, n) != 0) return -1;\n    *value = n == 2u ? (uint16_t)(((uint16_t)b[{high}] << 8) | b[{low_byte}]) : b[0];\n    return 0;\n}}\n\nint {low}_write(const {low}_bus *bus, uint8_t reg, uint16_t value)\n{{\n    uint8_t b[2];\n    uint8_t n = {low}_width(reg);\n    b[0] = n == 2u ? (uint8_t){first} : (uint8_t)value;\n    b[1] = (uint8_t){second};\n    return bus->write(bus->ctx, reg, b, n) != 0 ? -1 : 0;\n}}\n\nint {low}_update(const {low}_bus *bus, uint8_t reg, uint16_t mask, uint16_t bits)\n{{\n    uint16_t v;\n    if ({low}_read(bus, reg, &v) != 0) return -1;\n    return {low}_write(bus, reg, (uint16_t)((v & (uint16_t)~mask) | (bits & mask)));\n}}\n"
    );
    if let Some(body) = init {
        let v = if body.contains("&v)") { "    uint16_t v;\n" } else { "" };
        let t = if body.contains("for (t") { "    uint32_t t;\n" } else { "" };
        writeln!(c, "\nint {low}_init(const {low}_bus *bus)\n{{\n{v}{t}{body}    return 0;\n}}").ok();
    }
    if let Some((_, code)) = &reads {
        c += code;
    }
    let out = Path::new(o.need("out", USAGE)?);
    std::fs::create_dir(out).map_err(|e| format!("{} is not made: {e}. Name a folder that is not there yet", out.display()))?;
    sheet::write_new(&out.join(format!("{low}.h")), h.as_bytes())?;
    sheet::write_new(&out.join(format!("{low}.c")), c.as_bytes())?;
    Ok((format!("Wrote {low}.h and {low}.c into {}: {} registers. Give it read, write and delay_ms of your chip's library.\n", out.display(), regs.len()), 0))
}

//! `kernel-cli fault-handler --core cortex-m4 --ram 0x20000000:128KiB --out DIR` writes a fault handler that keeps the
//! registers across the reset; `kernel-cli fault-record LOG` reads the line the board prints after it rebooted.

use std::io::Write;
use std::path::Path;

use crate::crash::bits::{Status, set};
use crate::crash::program::Program;
use crate::elf_names::Names;
use crate::field;

pub const WRITE_USAGE: &str = "kernel-cli fault-handler --core cortex-m0|m0plus|m3|m4|m7|m33 --ram BASE:SIZE --out FOLDER\n\n  --ram  the RAM the stacks stand in; a stack pointer outside it is not read\n\nExit 0 written, 2 bad input or a file is there already.";
pub const READ_USAGE: &str = "kernel-cli fault-record LOG [--elf ELF]\n\nExit 0 read, 3 a fault record was found and decoded (the board did fault), 5 no whole record, 2 bad input.";

const HEADER: &str = include_str!("fault_record_c/fault_record.h");
const CORE: &str = include_str!("fault_record_c/fault_record.c");
const MARK: &str = "KFAULT1";

pub fn write_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(write(args))
}
pub fn read_cli(args: &[String]) -> (String, String, i32) {
    field::wrap(read(args))
}

fn handler(core: &str, base: u64, size: u64) -> String {
    let armv6 = core.starts_with("cortex-m0");
    let status = if armv6 { "0u, 0u, 0u, 0u".to_string() } else { "REG(0xE000ED28u), REG(0xE000ED2Cu), REG(0xE000ED34u), REG(0xE000ED38u)".to_string() };
    // With a data cache the record would stay in the cache over the reset: it is written back to RAM first.
    let clean = if core == "cortex-m7" { "    __asm volatile(\"dsb\");\n    for (uint32_t a = (uint32_t)&kf_record[0]; a < (uint32_t)&kf_record[17]; a += 32u)\n        REG(0xE000EF68u) = a; /* DCCMVAC */\n" } else { "" };
    format!(
        "/* The fault vectors for {core}. Made by `kernel-cli fault-handler`. Cortex-M only. */\n#include \"fault_record.h\"\n\n#define RAM_START 0x{base:08x}u\n#define RAM_END 0x{end:08x}u\n#define REG(a) (*(volatile uint32_t *)(a))\nextern volatile uint32_t kf_record[];\n\n/* The handler's own stack. The top of RAM will not do: the frame it has to read stands there. */\n__attribute__((used, aligned(8))) uint32_t kf_stack[128];\n\n__attribute__((used, noreturn)) static void kf_fault(uint32_t sp, uint32_t exc_return)\n{{\n    const uint32_t *frame = 0;\n    if ((sp & 3u) == 0u && sp >= RAM_START && sp <= RAM_END - 32u)\n        frame = (const uint32_t *)sp;\n    kf_save(frame, exc_return, sp, {status});\n{clean}    __asm volatile(\"dsb\");\n    REG(0xE000ED0Cu) = 0x05FA0004u; /* SYSRESETREQ */\n    __asm volatile(\"dsb\");\n    for (;;) {{\n    }}\n}}\n\n/* Thumb-1 only, so it assembles for every core. The handler moves to a stack of its own first: after a stack overflow\n * the old one cannot be used. */\n__attribute__((naked)) void HardFault_Handler(void)\n{{\n    __asm volatile(\n        \".syntax unified\\n\"\n        \"mov r1, lr\\n\"\n        \"movs r2, #4\\n\"\n        \"tst r1, r2\\n\"\n        \"beq 1f\\n\"\n        \"mrs r0, psp\\n\"\n        \"b 2f\\n\"\n        \"1: mrs r0, msp\\n\"\n        \"2: ldr r2, =kf_stack + 512\\n\"\n        \"msr msp, r2\\n\"\n        \"ldr r2, =kf_fault\\n\"\n        \"bx r2\\n\");\n}}\n{others}",
        end = base + size,
        others = if armv6 { String::new() } else { ["MemManage_Handler", "BusFault_Handler", "UsageFault_Handler"].map(|n| format!("void {n}(void) __attribute__((alias(\"HardFault_Handler\")));\n")).concat() },
    )
}

const README: &str = "1. Add fault_record.c and fault_handler.c to the build, and remove the project's own HardFault_Handler (and\n   MemManage, BusFault, UsageFault handlers).\n2. In the linker script, after .bss, add:\n       .noinit (NOLOAD) : { . = ALIGN(32); KEEP(*(.noinit.kfault)) } > RAM\n   Start-up code must not clear it, and a bootloader must not use that RAM.\n3. Early in main: kf_take(my_uart_putc);\n4. Keep the printed line and read it: kernel-cli fault-record board.log --elf firmware.elf\n";

fn write(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["core", "ram", "out"], &[], WRITE_USAGE)?;
    let core = o.need("core", WRITE_USAGE)?;
    if !["cortex-m0", "cortex-m0plus", "cortex-m3", "cortex-m4", "cortex-m7", "cortex-m33"].contains(&core) {
        return Err(format!("--core {core} is not one of the cores this handler is written for"));
    }
    let (b, s) = o.need("ram", WRITE_USAGE)?.split_once(':').ok_or("--ram is BASE:SIZE")?;
    let (base, size) = (crate::heap::bytes(b)?, crate::heap::bytes(s)?);
    if size < 256 || base % 8 != 0 || size % 8 != 0 || base + size > u64::from(u32::MAX) {
        return Err("--ram must be at least 256 bytes, 8-byte aligned, below 4 GiB".into());
    }
    let out = Path::new(o.need("out", WRITE_USAGE)?);
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let code = handler(core, base, size);
    let files = [("fault_record.h", HEADER), ("fault_record.c", CORE), ("fault_handler.c", code.as_str()), ("FAULT_HANDLER.txt", README)];
    if let Some((n, _)) = files.iter().find(|(n, _)| out.join(n).symlink_metadata().is_ok()) {
        return Err(format!("{n} is there already in {}: nothing was written", out.display()));
    }
    for (n, body) in files {
        std::fs::OpenOptions::new().write(true).create_new(true).open(out.join(n)).and_then(|mut f| f.write_all(body.as_bytes())).map_err(|e| format!("{n}: {e}"))?;
    }
    Ok((format!("Written to {}: fault_record.h, fault_record.c, fault_handler.c, FAULT_HANDLER.txt\n\n{README}", out.display()), 0))
}

fn crc32(words: &[u32]) -> u32 {
    let mut c = !0u32;
    for b in words.iter().flat_map(|w| w.to_le_bytes()) {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
        }
    }
    !c
}

/// The 17 words of one whole, undamaged record line.
pub(crate) fn record(line: &str) -> Option<Vec<u32>> {
    let at = line.find(MARK)?;
    let words: Vec<u32> = line[at + MARK.len()..].split_whitespace().take(17).filter(|w| w.len() == 8).filter_map(|w| u32::from_str_radix(w, 16).ok()).collect();
    (words.len() == 17 && line.ends_with('\n') && words[0] == 0x4B46_4C54 && crc32(&words[..16]) == words[16]).then_some(words)
}

/// What LR says. When a call stands in front of the address (`called`), LR is where that call returns to: when a function ends
/// in a call that never returns, that place is already the next function, so the address just before is looked up. With no call
/// there it is a pointer to a function, such as the `prvTaskExitError` that FreeRTOS gives to a new task.
fn returns(n: &Names, lr: u32, called: bool) -> String {
    if lr & 1 == 0 || !called {
        let lr = lr & !1;
        return n.find(u64::from(lr)).map_or(" (in no function of this ELF)".into(), |(f, off)| format!(" in {f} + 0x{off:x}"));
    }
    n.find(u64::from((lr & !1).saturating_sub(2))).map_or(" (in no function of this ELF)".into(), |(f, off)| format!(" in {f}, after the call that ends at + 0x{:x}", off + 2))
}

fn read(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["elf"], &[], READ_USAGE)?;
    let path = &o.files(1, READ_USAGE)?[0];
    let names = o.one("elf")?.map(Names::read).transpose()?;
    let code = o.one("elf")?.and_then(|p| Program::open(Path::new(p)).ok());
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    let (mut t, mut good, mut bad) = (String::new(), 0, 0);
    for (i, line) in text.split_inclusive('\n').enumerate() {
        if !line.contains(MARK) {
            continue;
        }
        let Some(words) = record(line) else {
            bad += 1;
            t += &format!("Not checked: line {}: the record is cut or damaged (length or checksum)\n", i + 1);
            continue;
        };
        good += 1;
        let [r0, r1, r2, r3, r12, lr, pc, xpsr] = [1, 2, 3, 4, 5, 6, 7, 8].map(|k| words[k]);
        let [exc, sp, cfsr, hfsr, mmfar, bfar, flags] = [9, 10, 11, 12, 13, 14, 15].map(|k| words[k]);
        let name = |a: u32| names.as_ref().map_or(String::new(), |n| n.find(u64::from(a & !1)).map_or(" (in no function of this ELF)".into(), |(f, off)| format!(" in {f} + 0x{off:x}")));
        t += &format!("Fault {good} (line {}):\n", i + 1);
        if flags & 1 != 0 {
            t += &format!("  The stack pointer 0x{sp:08x} was outside RAM or not aligned (a stack overflow does this): no registers were read.\n");
        } else {
            t += &format!("  PC 0x{pc:08x}{}\n  LR 0x{lr:08x}{}\n  R0 0x{r0:08x}  R1 0x{r1:08x}  R2 0x{r2:08x}  R3 0x{r3:08x}  R12 0x{r12:08x}  xPSR 0x{xpsr:08x}\n", name(pc), names.as_ref().map_or(String::new(), |n| returns(n, lr, code.as_ref().is_some_and(|c| c.call_before(lr).is_some()))));
        }
        t += &format!("  SP 0x{sp:08x}  EXC_RETURN 0x{exc:08x}  CFSR 0x{cfsr:08x}  HFSR 0x{hfsr:08x}\n");
        for (status, value) in [(Status::Cfsr, cfsr), (Status::Hfsr, hfsr)] {
            for b in set(status, value, None).0 {
                t += &format!("  {}: {}\n", b.name, b.plain);
            }
        }
        for (valid, register, value) in [(7, "MMFAR", mmfar), (15, "BFAR", bfar)] {
            if cfsr >> valid & 1 == 1 {
                t += &format!("  The address it could not access ({register}): 0x{value:08x}\n");
            }
        }
    }
    if good == 0 && bad == 0 {
        t = format!("No fault record ({MARK}) is in the file. That does not say that the board did not fault.\n");
    }
    let code = if bad > 0 || good == 0 { 5 } else { 3 };
    Ok((t, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `fail()` is 6 bytes and ends in `bl abort`; `next_fn` follows it.
    #[test]
    fn lr_behind_the_last_call_of_a_function_is_not_the_next_function() {
        let n = Names::of(vec![(0x0800_0100, 6, false, "fail".into()), (0x0800_0106, 8, false, "next_fn".into())]);
        assert_eq!(returns(&n, 0x0800_0107, true), " in fail, after the call that ends at + 0x6");
        assert_eq!(returns(&n, 0x0800_010b, true), " in next_fn, after the call that ends at + 0x4");
        // Not a return address, and an EXC_RETURN.
        assert_eq!(returns(&n, 0x0800_0106, false), " in next_fn + 0x0");
        assert_eq!(returns(&n, 0xffff_fff9, false), " (in no function of this ELF)");
    }

    /// From `objdump -d dropped-dwarf4.elf`: `caller` begins at 0x4a behind a branch, its `bl` at 0x54 returns to 0x58, and
    /// `here` begins at 0x64 behind `pop {r7, pc}`.
    #[test]
    fn lr_with_no_call_in_front_is_the_function_it_points_to() {
        let d = std::env::temp_dir().join(format!("kernel-fault-lr-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let elf = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/crash/dropped-dwarf4.elf");
        for (lr, want) in [(0x65, "LR 0x00000065 in here + 0x0\n"), (0x4b, "LR 0x0000004b in caller (also zz_caller) + 0x0\n"), (0x59, "LR 0x00000059 in caller (also zz_caller), after the call that ends at + 0xe\n")] {
            let mut w = vec![0x4B46_4C54u32, 0, 0, 0, 0, 0, lr, 0x64, 0x0100_0000, 0xffff_fffd, 0x2000_0100, 0, 0, 0, 0, 0];
            w.push(crc32(&w));
            let log = d.join("board.log");
            std::fs::write(&log, format!("{MARK} {}\n", w.iter().map(|x| format!("{x:08x}")).collect::<Vec<_>>().join(" "))).unwrap();
            let (said, err, code) = read_cli(&[log.to_string_lossy().into_owned(), "--elf".into(), elf.into()]);
            assert_eq!(code, 3, "{err}");
            assert!(said.contains(want), "{want}: {said}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}

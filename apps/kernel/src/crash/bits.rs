//! What each bit of the fault registers of a Cortex-M says. Read in these documents, and put in our own words:
//!
//! - Armv7-M (Cortex-M3, M4, M7): Arm DDI 0403E.e, Armv7-M Architecture Reference Manual. CFSR in B3.2.15, HFSR in
//!   B3.2.16, the address map in table B3-1, exception numbers in table B1-4, EXC_RETURN in tables B1-8 and B1-9, the
//!   stack frame in `PushStack()` of B1.5.6, what the saved pc means in `ReturnAddress()` there and in B1.5.14.
//! - What the saved pc points to, bit by bit: ST PM0214 Rev 10, 4.4.11 to 4.4.14. The two disagree about INVPC. By
//!   `ExceptionReturn()` in DDI 0403E.e, B1.5.8, the processor saves no new frame then, so the saved pc stays the one of
//!   the code that the handler had interrupted. PM0214, 4.4.11, says that it is the wrong return itself. The manual of
//!   the architecture is followed, and the page names both.
//! - Armv8-M with Mainline (Cortex-M33, M55, M85): Arm 107706 version 1.0, Armv8-M Exception Model User Guide, 3.1.2 to
//!   3.1.6. SFSR in ST PM0264 Rev 8, table 94, EXC_RETURN in its table 25. The table does not say what the saved pc is for
//!   INVEP and INVTRAN. QEMU raises both when the instruction at the target is fetched (target/arm/tcg/m_helper.c,
//!   EXCP_PREFETCH_ABORT), so they are treated like IACCVIOL.
//! - Armv6-M and Armv8-M Baseline (Cortex-M0, M0+, M1, M23) have none of these registers: Arm 107706, 3.1, and ST PM0215
//!   Rev 2, 2.4.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    /// Cortex-M0, M0+ and M1.
    V6,
    /// Cortex-M3, M4 and M7.
    V7,
    /// Cortex-M23.
    V8Base,
    /// Cortex-M33, M35P, M55, M85.
    V8Main,
}

impl Arch {
    pub const ALL: [Arch; 4] = [Arch::V6, Arch::V7, Arch::V8Base, Arch::V8Main];

    pub fn name(self) -> &'static str {
        match self {
            Arch::V6 => "Cortex-M0, M0+ or M1",
            Arch::V7 => "Cortex-M3, M4 or M7",
            Arch::V8Base => "Cortex-M23",
            Arch::V8Main => "Cortex-M33, M55 or M85",
        }
    }

    /// Whether it has CFSR, HFSR and the address registers.
    pub fn tells(self) -> bool {
        matches!(self, Arch::V7 | Arch::V8Main)
    }

    /// Tag_CPU_arch and Tag_CPU_arch_profile of the build attributes.
    pub fn of_tag(arch: u64, profile: u64) -> Option<Arch> {
        match arch {
            11 | 12 => Some(Arch::V6),
            10 if profile == u64::from(b'M') => Some(Arch::V7),
            13 => Some(Arch::V7),
            16 => Some(Arch::V8Base),
            17 | 21 => Some(Arch::V8Main),
            _ => None,
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            Arch::V6 => "ST PM0215 Rev 2, 2.4 (Cortex-M0), and Arm 107706 version 1.0, 3.1",
            Arch::V7 => "Arm DDI 0403E.e, B3.2.15 and B3.2.16, with ST PM0214 Rev 10, 4.4.11 to 4.4.14, for what the stacked pc points to",
            Arch::V8Base => "Arm 107706 version 1.0, 3.1",
            Arch::V8Main => "Arm 107706 version 1.0, 3.1.2 to 3.1.6, with ST PM0264 Rev 8, tables 76 to 79 and 94, for what the stacked pc points to",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Cfsr,
    Hfsr,
    Sfsr,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self { Status::Cfsr => "CFSR", Status::Hfsr => "HFSR", Status::Sfsr => "SFSR" }
    }
}

/// What the pc in the saved frame is, when this bit is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pc {
    /// The instruction that did it.
    Here,
    /// The address that could not be run. What sent the processor there is not at this address.
    Target,
    /// Some place after the instruction that did it.
    Later,
    /// The frame was not written, or not all of it.
    NoFrame,
    /// The manual ties nothing to the pc.
    Untied,
    /// Only says that an address register or another register counts.
    Flag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bit {
    pub of: Status,
    pub bit: u8,
    pub name: &'static str,
    /// For a headline.
    pub short: &'static str,
    pub plain: &'static str,
    pub pc: Pc,
}

const fn b(of: Status, bit: u8, name: &'static str, pc: Pc, short: &'static str, plain: &'static str) -> Bit {
    Bit { of, bit, name, short, plain, pc }
}

use Status::{Cfsr, Hfsr, Sfsr};

pub const STKOF: &str = "STKOF";

pub const BITS: &[Bit] = &[
    b(Cfsr, 0, "IACCVIOL", Pc::Target, "MemManage fault, instruction access violation", "The processor tried to execute from an address where execution is not allowed: an MPU region without execute permission, or an execute-never region such as the peripherals. MMFAR is not written."),
    b(Cfsr, 1, "DACCVIOL", Pc::Here, "MemManage fault, data access violation", "A load or store accessed an address that the MPU does not allow. MMFAR holds the address only if MMARVALID is set."),
    b(Cfsr, 3, "MUNSTKERR", Pc::Untied, "MemManage fault during unstacking on exception return", "On return from a handler, the registers could not be read from the stack, because the MPU does not allow it. MMFAR is not written."),
    b(Cfsr, 4, "MSTKERR", Pc::NoFrame, "MemManage fault during stacking on exception entry", "On exception entry, the registers could not be written to the stack, because the MPU does not allow it. The stacked registers may be wrong. MMFAR is not written."),
    b(Cfsr, 5, "MLSPERR", Pc::Untied, "MemManage fault during lazy floating-point stacking", "The floating-point registers are stacked late, when a handler first uses the FPU. The MPU does not allow it at their place on the stack."),
    b(Cfsr, 7, "MMARVALID", Pc::Flag, "", "The address in MMFAR is valid."),
    b(Cfsr, 8, "IBUSERR", Pc::Target, "Bus fault on an instruction fetch", "An instruction fetch caused a bus error, and the processor then tried to execute that instruction. BFAR is not written."),
    b(Cfsr, 9, "PRECISERR", Pc::Here, "Precise bus fault on a load or store", "A load or store caused a bus error, and the stacked pc points to that instruction. BFAR holds the address only if BFARVALID is set."),
    b(Cfsr, 10, "IMPRECISERR", Pc::Later, "Imprecise bus fault on a load or store", "A load or store caused a bus error, but it was reported after the processor had moved on. The stacked pc does not point to that instruction, and BFAR is not written."),
    b(Cfsr, 11, "UNSTKERR", Pc::Untied, "Bus fault during unstacking on exception return", "On return from a handler, reading the registers from the stack caused a bus error. BFAR is not written."),
    b(Cfsr, 12, "STKERR", Pc::NoFrame, "Bus fault during stacking on exception entry", "On exception entry, writing the registers to the stack caused a bus error. The stack pointer may be outside RAM, for example after a stack overflow. The stacked registers may be wrong. BFAR is not written."),
    b(Cfsr, 13, "LSPERR", Pc::Untied, "Bus fault during lazy floating-point stacking", "The floating-point registers are stacked late, when a handler first uses the FPU. Writing them to the stack caused a bus error."),
    b(Cfsr, 15, "BFARVALID", Pc::Flag, "", "The address in BFAR is valid."),
    b(Cfsr, 16, "UNDEFINSTR", Pc::Here, "Usage fault, undefined instruction", "The processor tried to execute an undefined instruction."),
    b(Cfsr, 17, "INVSTATE", Pc::Target, "Usage fault, invalid state", "The processor tried to execute an instruction in an invalid state. Most often the Thumb bit is not set: a branch used a function pointer or a saved return address whose lowest bit is 0."),
    b(Cfsr, 18, "INVPC", Pc::Untied, "Usage fault, invalid EXC_RETURN", "A handler returned with an invalid EXC_RETURN value. The stacked pc is most likely in the code that the handler interrupted, so check the end of the handler and the value it returned with. This follows Arm's manual (DDI 0403E.e, B1.5.8). ST's manual says that the stacked pc points to the invalid return itself (PM0214 Rev 10, 4.4.11)."),
    b(Cfsr, 19, "NOCP", Pc::Here, "Usage fault, no coprocessor", "The program used a coprocessor that is missing or not enabled. Most often this is the FPU, which must be enabled in CPACR."),
    b(Cfsr, 20, STKOF, Pc::NoFrame, "Usage fault, stack overflow", "The stack pointer would have gone below the limit in MSPLIM or PSPLIM. If this happens during stacking on exception entry, the stacked registers are not valid."),
    b(Cfsr, 24, "UNALIGNED", Pc::Here, "Usage fault, unaligned access", "A load or store used an address that is not a multiple of its size. LDM, STM, LDRD, STRD and exclusive accesses always fault in that case. Other accesses fault if UNALIGN_TRP is set in CCR, and on some chips also in Device memory, such as external RAM at 0xC0000000 without an MPU region."),
    b(Cfsr, 25, "DIVBYZERO", Pc::Here, "Usage fault, divide by zero", "SDIV or UDIV with a divisor of 0. This faults only if DIV_0_TRP is set in CCR."),
    b(Hfsr, 1, "VECTTBL", Pc::Untied, "Hard fault on a vector table read", "Reading the address of a handler from the vector table caused a bus error. The stacked pc is the code that ran before, not the source of the fault."),
    b(Hfsr, 30, "FORCED", Pc::Flag, "", "Another fault escalated to this hard fault, because its own handler is not enabled or could not run. CFSR shows which one."),
    b(Hfsr, 31, "DEBUGEVT", Pc::Here, "Hard fault from a debug event", "A debug event with no debugger active, such as a breakpoint instruction (BKPT). Assertions often end in one."),
    b(Sfsr, 0, "INVEP", Pc::Target, "SecureFault, invalid entry point", "Non-secure code branched into secure code at an address that is not a valid entry point."),
    b(Sfsr, 1, "INVIS", Pc::Untied, "SecureFault, invalid integrity signature", "On return from a handler, the integrity signature in a secure stack frame was invalid."),
    b(Sfsr, 2, "INVER", Pc::Untied, "SecureFault, invalid EXC_RETURN", "A handler returned with an EXC_RETURN value that does not match the security state."),
    b(Sfsr, 3, "AUVIOL", Pc::Here, "SecureFault, attribution unit violation", "Non-secure code accessed an address that is marked secure."),
    b(Sfsr, 4, "INVTRAN", Pc::Target, "SecureFault, invalid transition to non-secure code", "A branch left secure code without being marked as a branch to non-secure code."),
    b(Sfsr, 5, "LSPERR", Pc::Untied, "SecureFault during lazy floating-point stacking", "The floating-point registers are stacked late, when a handler first uses the FPU. The security rules do not allow it at their place on the stack."),
    b(Sfsr, 6, "SFARVALID", Pc::Flag, "", "The address in SFAR is valid."),
    b(Sfsr, 7, "LSERR", Pc::Untied, "SecureFault, lazy floating-point state error", "An error occurred while lazy stacking of the floating-point registers was activated or deactivated."),
];

pub fn find(name: &str) -> Option<&'static Bit> {
    BITS.iter().find(|b| b.name == name)
}

/// The bits that are set, and the numbers of those that the manual does not define.
pub fn set(of: Status, value: u32, arch: Option<Arch>) -> (Vec<&'static Bit>, Vec<u8>) {
    let known = |n: &u8| BITS.iter().find(|b| b.of == of && b.bit == *n && !(b.name == STKOF && arch == Some(Arch::V7)));
    let all: Vec<u8> = (0..32).filter(|n| value >> n & 1 == 1).collect();
    (all.iter().filter_map(known).collect(), all.iter().filter(|n| known(n).is_none()).copied().collect())
}

/// Whether a value is what the processor puts into lr when an exception begins.
pub fn is_exc_return(v: u32) -> bool {
    // FF and then ones down to bit 7: PM0264 table 25. On Armv7-M ones down to bit 5: DDI 0403E.e, B1.5.8.
    // All ones is what lr holds after a reset.
    (0xffff_ff80..0xffff_ffff).contains(&v)
}

/// What EXC_RETURN says of the code that was running.
pub fn exc_return(v: u32, arch: Option<Arch>) -> Result<String, String> {
    let old = !matches!(arch, Some(Arch::V8Base | Arch::V8Main));
    let listed = [0xe1, 0xe9, 0xed, 0xf1, 0xf9, 0xfd].contains(&(v & 0xff));
    if !is_exc_return(v) || (matches!(arch, Some(Arch::V6 | Arch::V7)) && !listed) || (arch == Some(Arch::V6) && v & 0x10 == 0) {
        return Err(format!("{v:#010x} is not a valid EXC_RETURN for this processor, according to the manual."));
    }
    let mode = if v & 8 != 0 { "the fault came from thread mode (not a handler)" } else { "the fault came from handler mode (another handler was running)" };
    let stack = if v & 4 != 0 { "and the exception frame is on the process stack (PSP)" } else { "and the exception frame is on the main stack (MSP)" };
    let float = if v & 0x10 == 0 { ", with space for the floating-point registers" } else { "" };
    let safe = if old && listed { "" } else if v & 0x40 != 0 { ". This is the secure stack" } else { ". This is the non-secure stack" };
    Ok(format!("{mode}, {stack}{float}{safe}."))
}

/// The exception whose handler was running, from the lowest nine bits of xPSR.
pub fn exception(xpsr: u32) -> Option<String> {
    Some(match xpsr & 0x1ff {
        0 => return None,
        2 => "NMI".into(),
        3 => "HardFault".into(),
        4 => "MemManage".into(),
        5 => "BusFault".into(),
        6 => "UsageFault".into(),
        7 => "SecureFault".into(),
        11 => "SVCall".into(),
        12 => "DebugMonitor".into(),
        14 => "PendSV".into(),
        15 => "SysTick".into(),
        n if n >= 16 => format!("interrupt {} (IRQ{})", n - 16, n - 16),
        n => format!("exception {n}, reserved in the manual"),
    })
}

/// What lies at an address by the address map of the architecture. A chip may use it in another way.
pub fn region(at: u32) -> &'static str {
    match at {
        0..0x2000_0000 => "the code region, usually flash",
        0x2000_0000..0x4000_0000 => "the SRAM region",
        0x4000_0000..0x6000_0000 => "the peripheral region",
        0x6000_0000..0xa000_0000 => "the region for external RAM",
        0xa000_0000..0xe000_0000 => "the region for external devices",
        _ => "the system region",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(of: Status, v: u32, a: Option<Arch>) -> (Vec<&'static str>, Vec<u8>) {
        let (k, u) = set(of, v, a);
        (k.iter().map(|b| b.name).collect(), u)
    }

    #[test]
    fn every_bit_has_its_place() {
        // The whole of CFSR as CMSIS names it (core_cm33.h, SCB_CFSR_..._Pos), typed from there and not from the table.
        let cmsis = [("IACCVIOL", 0), ("DACCVIOL", 1), ("MUNSTKERR", 3), ("MSTKERR", 4), ("MLSPERR", 5), ("MMARVALID", 7), ("IBUSERR", 8), ("PRECISERR", 9), ("IMPRECISERR", 10), ("UNSTKERR", 11), ("STKERR", 12), ("LSPERR", 13), ("BFARVALID", 15), ("UNDEFINSTR", 16), ("INVSTATE", 17), ("INVPC", 18), ("NOCP", 19), ("STKOF", 20), ("UNALIGNED", 24), ("DIVBYZERO", 25)];
        assert_eq!(BITS.iter().filter(|b| b.of == Cfsr).map(|b| (b.name, b.bit)).collect::<Vec<_>>(), cmsis);
        assert_eq!(names(Cfsr, 0x8200, None), (vec!["PRECISERR", "BFARVALID"], vec![]));
        assert_eq!(names(Cfsr, 1 << 20, Some(Arch::V7)), (vec![], vec![20]), "a Cortex-M4 has no stack limit");
        assert_eq!(names(Cfsr, 1 << 20, Some(Arch::V8Main)), (vec!["STKOF"], vec![]));
        assert_eq!(names(Cfsr, 0x44, None), (vec![], vec![2, 6]));
        assert_eq!(names(Hfsr, 0xc000_0002, None), (vec!["VECTTBL", "FORCED", "DEBUGEVT"], vec![]));
        assert_eq!(names(Sfsr, 0xff, None).0.len(), 8);
    }

    #[test]
    fn a_return_value_is_told_from_an_address() {
        for v in [0xffff_fff1, 0xffff_fff9, 0xffff_fffd, 0xffff_ffe1, 0xffff_ffe9, 0xffff_ffed] {
            assert!(exc_return(v, Some(Arch::V7)).is_ok(), "{v:x}");
        }
        assert!(exc_return(0xffff_ffe9, Some(Arch::V7)).unwrap().contains("main stack (MSP), with space"));
        assert_eq!(exc_return(0xffff_fffd, Some(Arch::V7)).unwrap(), "the fault came from thread mode (not a handler), and the exception frame is on the process stack (PSP).");
        assert!(exc_return(0xffff_fff5, Some(Arch::V7)).is_err());
        assert!(exc_return(0xffff_ffe9, Some(Arch::V6)).is_err(), "a Cortex-M0 has no floating-point unit");
        assert!(exc_return(0xffff_ffbc, Some(Arch::V8Main)).unwrap().contains("the non-secure stack"));
        assert!(exc_return(0xffff_ffbc, Some(Arch::V7)).is_err());
        assert!(!is_exc_return(0xffff_ff00) && !is_exc_return(0xe000_0000));
    }
}

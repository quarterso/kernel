//! Crashes in the form in which people really paste them, out of public places, with what a person reads from each. Only
//! the lines with registers are kept, and each has its address. The ones marked "by its code" come from a program's own
//! source, where no public paste was found.

use kernel::crash::read::{read, Crash, Reg};
use kernel::crash::{bits::Arch, look};

use Reg::*;

struct Paste {
    from: &'static str,
    text: &'static str,
    /// Every register that a person would write down.
    regs: &'static [(Reg, u32)],
    /// The bits of CFSR, HFSR and SFSR that are set.
    bits: &'static [&'static str],
    /// Words of the stack.
    stack: usize,
}

const ALL: &[Paste] = &[
    Paste {
        from: "Zephyr: https://github.com/zephyrproject-rtos/zephyr/issues/53871",
        text: "[00:05:43.660,247] <err> os: ***** USAGE FAULT *****\n[00:05:43.660,278] <err> os:   Unaligned memory access\n[00:05:43.660,278] <err> os: r0/a1:  0x00005199  r1/a2:  0x00000000  r2/a3:  0xffff8726\n[00:05:43.660,308] <err> os: r3/a4:  0x00000020 r12/ip:  0x2002817c r14/lr:  0x00030eb5\n[00:05:43.660,308] <err> os:  xpsr:  0x81000000\n[00:05:43.660,339] <err> os: Faulting instruction address (r15/pc): 0x00030e9e\n[00:05:43.660,369] <err> os: >>> ZEPHYR FATAL ERROR 0: CPU exception on CPU 0\n[00:05:43.660,400] <err> os: Current thread: 0x20020288 (unknown)\n",
        regs: &[(Cfsr, 0x0100_0000), (R(0), 0x5199), (R(1), 0), (R(2), 0xffff_8726), (R(3), 0x20), (R(12), 0x2002_817c), (Lr, 0x30eb5), (Xpsr, 0x8100_0000), (Pc, 0x30e9e)],
        bits: &["UNALIGNED"],
        stack: 0,
    },
    Paste {
        from: "Zephyr with floating point: https://github.com/rbaron/b-parasite/issues/247",
        text: "[00:00:00.000,000] <err> os: ***** BUS FAULT *****\n[00:00:00.000,000] <err> os:   Imprecise data bus error\n[00:00:00.000,000] <err> os: r0/a1:  0x0004ea44  r1/a2:  0x00050d85  r2/a3:  0x00050d85\n[00:00:00.000,000] <err> os: r3/a4:  0x0000ac2b r12/ip:  0xd0000000 r14/lr:  0x2000c9d8\n[00:00:00.000,000] <err> os:  xpsr:  0x0000ac00\n[00:00:00.000,000] <err> os: s[ 0]:  0x001898e0  s[ 1]:  0x00000000  s[ 2]:  0x0004ea44  s[ 3]:  0x00050d85\n[00:00:00.000,000] <err> os: fpscr:  0xd0000000\n[00:00:00.000,000] <err> os: Faulting instruction address (r15/pc): 0x0000001a\n",
        regs: &[(Cfsr, 0x400), (R(0), 0x4ea44), (R(1), 0x50d85), (R(2), 0x50d85), (R(3), 0xac2b), (R(12), 0xd000_0000), (Lr, 0x2000_c9d8), (Xpsr, 0xac00), (Pc, 0x1a)],
        bits: &["IMPRECISERR"],
        stack: 0,
    },
    Paste {
        from: "the handler that goes round with FreeRTOS, by hand: https://forums.freertos.org/t/how-to-catch-code-that-caused-the-hard-fault/6687",
        text: "[Hard fault handler - all numbers in hex]\nR0 = a0146068\nR1 = 200013a4\nR2 = a0146068\nR3 = a0146068\nR12 = 0\nLR [R14] = 800d1f1  subroutine call return address\nPC [R15] = 800c3bc  program counter\nPSR = 100000f\nBFAR = a014606c\nCFSR = 8200\nHFSR = 40000000\nDFSR = a\nAFSR = 0\n",
        regs: &[(R(0), 0xa014_6068), (R(1), 0x2000_13a4), (R(2), 0xa014_6068), (R(3), 0xa014_6068), (R(12), 0), (Lr, 0x0800_d1f1), (Pc, 0x0800_c3bc), (Xpsr, 0x0100_000f), (Bfar, 0xa014_606c), (Cfsr, 0x8200), (Hfsr, 0x4000_0000)],
        bits: &["PRECISERR", "BFARVALID", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "Mbed OS: https://github.com/edge-ml/nicla-sense-me-fw/issues/2",
        text: "++ MbedOS Fault Handler ++\n\nFaultType: HardFault\n\nContext:\nR   0: 00000000\nR   1: 00050688\nR   2: 00000028\nR   3: 20010000\nR   8: 00000001\nR  10: 00410250\nR  11: 000007F7\nR  12: FFFFFFFF\nSP   : 200047E0\nLR   : 00017935\nPC   : 0001793C\nxPSR : 210F0000\nPSP  : 20004778\nMSP  : 2000FFC0\nCPUID: 410FC241\nHFSR : 40000000\nMMFSR: 00000000\nBFSR : 00000082\nUFSR : 00000000\nDFSR : 00000000\nAFSR : 00000000\nBFAR : 20010004\nMode : Thread\nPriv : Privileged\nStack: PSP\n\n-- MbedOS Fault Handler --\n",
        regs: &[(R(0), 0), (R(1), 0x50688), (R(2), 0x28), (R(3), 0x2001_0000), (R(8), 1), (R(10), 0x0041_0250), (R(11), 0x7f7), (R(12), 0xffff_ffff), (Sp, 0x2000_47e0), (Lr, 0x17935), (Pc, 0x1793c), (Xpsr, 0x210f_0000), (Hfsr, 0x4000_0000), (Mmfsr, 0), (Bfsr, 0x82), (Ufsr, 0), (Cfsr, 0x8200), (Bfar, 0x2001_0004)],
        bits: &["PRECISERR", "BFARVALID", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "Mbed OS without leading zeros: https://github.com/sparkfun/Arduino_Apollo3/issues/454",
        text: "++ MbedOS Fault Handler ++\n\nFaultType: HardFault\n\nContext:\nR8: 0\nR12: 23949\nSP   : 10006E48\nLR   : 10F2D\nPC   : A3009150\nxPSR : 0\nPSP  : 10006DE0\nMSP  : 1005FF70\nCPUID: 410FC241\nHFSR : 40000000\nMMFSR: 1\nBFSR : 0\nUFSR : 0\nDFSR : 0\nAFSR : 0\nMode : Thread\nPriv : Privileged\n",
        regs: &[(R(8), 0), (R(12), 0x23949), (Sp, 0x1000_6e48), (Lr, 0x10f2d), (Pc, 0xa300_9150), (Xpsr, 0), (Hfsr, 0x4000_0000), (Mmfsr, 1), (Bfsr, 0), (Ufsr, 0), (Cfsr, 1)],
        bits: &["IACCVIOL", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "RIOT: https://github.com/RIOT-OS/RIOT/issues/21010",
        text: "2024-11-19 15:58:25,186 # Context before hardfault:\n2024-11-19 15:58:25,188 #    r0: 0x00000002\n2024-11-19 15:58:25,189 #    r1: 0x20000aa8\n2024-11-19 15:58:25,191 #    r2: 0x00000001\n2024-11-19 15:58:25,193 #    r3: 0x00000000\n2024-11-19 15:58:25,194 #   r12: 0x20000408\n2024-11-19 15:58:25,196 #    lr: 0x0800106b\n2024-11-19 15:58:25,197 #    pc: 0x0878306a\n2024-11-19 15:58:25,199 #   psr: 0x6100000e\n2024-11-19 15:58:25,200 # FSR/FAR:\n2024-11-19 15:58:25,202 #  CFSR: 0x00000100\n2024-11-19 15:58:25,203 #  HFSR: 0x40000000\n2024-11-19 15:58:25,205 #  DFSR: 0x00000008\n2024-11-19 15:58:25,206 #  AFSR: 0x00000000\n2024-11-19 15:58:25,207 # Misc\n2024-11-19 15:58:25,209 # EXC_RET: 0xfffffff1\n2024-11-19 15:58:25,212 # Hard fault occurred in ISR number -2\n2024-11-19 15:58:25,217 # In GDB:\n2024-11-19 15:58:25,219 #   set $pc=0x878306a\n2024-11-19 15:58:25,220 #   frame 0\n",
        regs: &[(R(0), 2), (R(1), 0x2000_0aa8), (R(2), 1), (R(3), 0), (R(12), 0x2000_0408), (Lr, 0x0800_106b), (Pc, 0x0878_306a), (Xpsr, 0x6100_000e), (Cfsr, 0x100), (Hfsr, 0x4000_0000), (ExcReturn, 0xffff_fff1)],
        bits: &["IBUSERR", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "Mynewt: https://github.com/apache/mynewt-nimble/issues/532",
        text: "001490 Unhandled interrupt (3), exception sp 0x2000ff78\n001490  r0:0x2000860f  r1:0x00000000  r2:0x00000050  r3:0x00000000\n001490  r4:0x0000001c  r5:0x0000001c  r6:0x2000d1e8  r7:0x00000001\n001490  r8:0x01ab3f00  r9:0x00000001 r10:0x000005d2 r11:0x00000000\n001490 r12:0x00000080  lr:0x00013223  pc:0x00012b18 psr:0x41000011\n001490 ICSR:0x00421003 HFSR:0x40000000 CFSR:0x01000000\n001490 BFAR:0xe000ed38 MMFAR:0xe000ed34\n",
        regs: &[(Sp, 0x2000_ff78), (R(0), 0x2000_860f), (R(1), 0), (R(2), 0x50), (R(3), 0), (R(4), 0x1c), (R(5), 0x1c), (R(6), 0x2000_d1e8), (R(7), 1), (R(8), 0x01ab_3f00), (R(9), 1), (R(10), 0x5d2), (R(11), 0), (R(12), 0x80), (Lr, 0x13223), (Pc, 0x12b18), (Xpsr, 0x4100_0011), (Hfsr, 0x4000_0000), (Cfsr, 0x0100_0000), (Bfar, 0xe000_ed38), (Mmfar, 0xe000_ed34)],
        bits: &["UNALIGNED", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "Trusted Firmware-M: https://github.com/FreeRTOS/iot-reference-stm32u5/issues/84",
        text: "FATAL ERROR: HardFault\nHere is some context for the exception:\n    EXC_RETURN (LR): 0xFFFFFFBD\n    Exception came from non-secure FW in thread mode.\n    xPSR:    0x20000003\n    MSP:     0x30022BF8\n    PSP:     0x3002E6F8\n    MSP_NS:  0x200BF3F0\n    PSP_NS:  0x2005C5B8\n    Exception frame at: 0x2005C5B8\n        R0:   0x00000201\n        R1:   0x00000000\n        R2:   0x00000200\n        R3:   0x00000201\n        R12:  0x0000000A\n        LR:   0x080EBCA9\n        PC:   0x080EB0F2\n        xPSR: 0x21000000\n    CFSR:  0x00000000\n    BFSR:  0x00000000\n    BFAR:  Not Valid\n    MMFSR: 0x00000000\n    MMFAR: Not Valid\n    UFSR:  0x00000000\n    HFSR:  0x40000000\n    SFSR:  0x00000048\n    SFAR: 0x00000201\n",
        regs: &[(ExcReturn, 0xffff_ffbd), (R(0), 0x201), (R(1), 0), (R(2), 0x200), (R(3), 0x201), (R(12), 0xa), (Lr, 0x080e_bca9), (Pc, 0x080e_b0f2), (Xpsr, 0x2100_0000), (Cfsr, 0), (Bfsr, 0), (Mmfsr, 0), (Ufsr, 0), (Hfsr, 0x4000_0000), (Sfsr, 0x48), (Sfar, 0x201)],
        bits: &["FORCED", "AUVIOL", "SFARVALID"],
        stack: 0,
    },
    Paste {
        from: "PX4: https://github.com/PX4/PX4-Autopilot/issues/27735",
        text: " Type:Hard Fault in file:chip/imxrt_irq.c at line: 263 running task: mavlink_if0\n FW git-hash: c4abeed3a4d9f234f59b83992a44dac7ed8b0bd0\n Processor registers: from 0x2001c5cc\n r0:0x2001e090 r1:0x2001c6e8  r2:0x2a300110  r3:0x3012fb3d  r4:0x2001e090  r5:0x2001d638 r6:0x2001c6e8 r7:0xc0aaf882\n r8:0x2001d200 r9:0x00000000 r10:0x00000000 r11:0x2001d670 r12:0x2001c640  sp:0x2001c6a0 lr:0x3012fb43 pc:0x2fb20542\n xpsr:0x61000000 basepri:0x000000f0 control:0x00000004\n exe return:0xffffffe9\n Fault status registers: from NVIC\n cfsr:0x00000100 hfsr:0x00000000  dfsr:0x00000000  mmfsr:0x00000000  bfsr:0x00000000 afsr:0x00000000 abfsr:0x00000000 \n IRQ stack: \n  top:    0x2024ab68\n  sp:     0x2024ab20 Valid\n  bottom: 0x2024a368\n User stack: \n  top:    0x2001c8a8\n  sp:     0x2001c6a0 Valid\nInterrupt sp memory region, stack pointer lies within stack\n0x2024b2c8 0x060a0500\n0x2024b2c4 0x00000030\n",
        regs: &[(R(0), 0x2001_e090), (R(1), 0x2001_c6e8), (R(2), 0x2a30_0110), (R(3), 0x3012_fb3d), (R(4), 0x2001_e090), (R(5), 0x2001_d638), (R(6), 0x2001_c6e8), (R(7), 0xc0aa_f882), (R(8), 0x2001_d200), (R(9), 0), (R(10), 0), (R(11), 0x2001_d670), (R(12), 0x2001_c640), (Sp, 0x2001_c6a0), (Lr, 0x3012_fb43), (Pc, 0x2fb2_0542), (Xpsr, 0x6100_0000), (ExcReturn, 0xffff_ffe9), (Cfsr, 0x100), (Hfsr, 0), (Mmfsr, 0), (Bfsr, 0)],
        bits: &["IBUSERR"],
        stack: 2,
    },
    Paste {
        from: "NuttX: https://nuttx.apache.org/docs/12.3.0/guides/cortexmhardfaults.html",
        text: "Assertion failed at file:armv7-m/up_hardfault.c line: 184 task: hpwork\nsp:     10001eb4\nIRQ stack:\n  base: 10001f00\n  size: 000003fc\n10001ea0: 1b02d961 1b03f07e 10001eb4 10005ed8 1a0312ab 1b03f600 000000b8 1b02d961\nsp:     10005e50\nUser stack:\n  base: 10005ed8\n  size: 00000f9c\n10005e40: 00000000 00000000 00000000 1b02d587 10004900 00000000 005b8d7f 00000000\n10005e60: 1a030f2e 00000000 00000000 00001388 00000000 00000005 10001994 00000000\nR0: ffffffff 00000000 00000016 00000000 00000000 00000000 00000000 00000000\nR8: 100036d8 00000000 00000000 004c4b40 10001370 10005e50 1b02b20b 1b02d596\nxPSR: 41000000 BASEPRI: 00000000 CONTROL: 00000000\nEXC_RETURN: ffffffe9\n",
        regs: &[(R(0), 0xffff_ffff), (R(1), 0), (R(2), 0x16), (R(3), 0), (R(4), 0), (R(5), 0), (R(6), 0), (R(7), 0), (R(8), 0x1000_36d8), (R(9), 0), (R(10), 0), (R(11), 0x004c_4b40), (R(12), 0x1000_1370), (Sp, 0x1000_5e50), (Lr, 0x1b02_b20b), (Pc, 0x1b02_d596), (Xpsr, 0x4100_0000), (ExcReturn, 0xffff_ffe9)],
        bits: &[],
        stack: 12,
    },
    Paste {
        from: "RepRapFirmware: https://github.com/Duet3D/RepRapFirmware/issues/935",
        text: "Last software reset at 2023-10-29 11:07, reason: HardFault invState, Gcodes spinning, available RAM 4516, slot 2\nSoftware reset code 0x4063 HFSR 0x40000000 CFSR 0x00020000 ICSR 0x00487803 BFAR 0xe000ed38 SP 0x20011fa8 Task NETW Freestk 482 ok\nStack: 000001ae 20032c0a 0000000a 00000000 20032c0a 0009dff9 00000000 600f0000 00000000 00000000 00000000 00000000 20031a2c 00000800 20034d50 2002bf30 20018668 2002bd9d 20018668 2001e880 0002fedf\nError status: 0x04\n",
        regs: &[(Hfsr, 0x4000_0000), (Cfsr, 0x20000), (Bfar, 0xe000_ed38), (Sp, 0x2001_1fa8)],
        bits: &["INVSTATE", "FORCED"],
        stack: 21,
    },
    Paste {
        from: "MicroPython: https://github.com/micropython/micropython/issues/19902",
        text: "HardFault exception caught:\n\nCPU registers:\nR0:   60190300 R1:   003FFE6C R2:   00002800 R3:   00000000\nR4:   0002D638 R5:   60190300 R6:   00000001 R7:   00031AF0\nR8:   00027D4F R9:   00031AF8 R10:  003FFF38 R11:  003FFF38\nR12:  00011347 R13:  003FFE38 R14:  0000EA1B R15:  0000E9E6\nxPSR: 45000C00\n\nDebug registers:\nCFSR: 00008200 HFSR: 40000000 DFSR: 00000000 MMFAR: 00000000 BFAR: 60190300\nCFSR.IACCVIOL:    0 CFSR.DACCVIOL:   0 CFSR.MUNSTKERR: 0 CFSR.MSTKERR:   0\nCFSR.MLSPERR:     0 CFSR.MMARVALID:  0 CFSR.IBUSERR:   0 CFSR.PRECISERR: 1\nCFSR.IMPRECISERR: 0 CFSR.UNSTKERR:   0 CFSR.STKERR:    0 CFSR.LSPERR:    0\nCFSR.BFARVALID:   1 CFSR.UNDEFINSTR: 0 CFSR.INVSTATE:  0 CFSR.INVPC:     0\nCFSR.NOCP:        0 CFSR.UNALIGNED:  0 CFSR.DIVBYZERO: 0\nHFSR.VECTTBL:     0 HFSR.FORCED:     1 HFSR.DEBUGEVT:  0\n",
        regs: &[(R(0), 0x6019_0300), (R(1), 0x003f_fe6c), (R(2), 0x2800), (R(3), 0), (R(4), 0x2d638), (R(5), 0x6019_0300), (R(6), 1), (R(7), 0x31af0), (R(8), 0x27d4f), (R(9), 0x31af8), (R(10), 0x003f_ff38), (R(11), 0x003f_ff38), (R(12), 0x11347), (Sp, 0x003f_fe38), (Lr, 0xea1b), (Pc, 0xe9e6), (Xpsr, 0x4500_0c00), (Cfsr, 0x8200), (Hfsr, 0x4000_0000), (Mmfar, 0), (Bfar, 0x6019_0300)],
        bits: &["PRECISERR", "BFARVALID", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "Playdate: https://github.com/boozook/playdate/issues/620",
        text: "--- crash at 2026/08/19 14:21:39---\nbuild:057d750f-3.1.1-release.210171-gitlab-runner\n   r0:c2298d2d    r1:00000000     r2:6000c5b0    r3: 43efffff\n  r12:00000000    lr:6000166f     pc:00000000   psr: 600f0000\n cfsr:00000001  hfsr:00000000  mmfar:00000000  bfar: 00000000\nrcccsr:00000000\nheap allocated: 51136\n",
        regs: &[(R(0), 0xc229_8d2d), (R(1), 0), (R(2), 0x6000_c5b0), (R(3), 0x43ef_ffff), (R(12), 0), (Lr, 0x6000_166f), (Pc, 0), (Xpsr, 0x600f_0000), (Cfsr, 1), (Hfsr, 0), (Mmfar, 0), (Bfar, 0)],
        bits: &["IACCVIOL"],
        stack: 0,
    },
    Paste {
        from: "Teensy CrashReport: https://github.com/vjmuzik/NativeEthernet/issues/37",
        text: "CrashReport:\n  A problem occurred at (system time) 13:32:9\n  Code was executing from address 0x42D4\n  CFSR: 82\n  (DACCVIOL) Data Access Violation\n  (MMARVALID) Accessed Address: 0x4 (nullptr)\n  Check code at 0x42D4 - very likely a bug!\n  Run \"addr2line -e mysketch.ino.elf 0x42D4\" for filename & line number.\n",
        regs: &[(Pc, 0x42d4), (Cfsr, 0x82), (Mmfar, 4)],
        bits: &["DACCVIOL", "MMARVALID"],
        stack: 0,
    },
    Paste {
        from: "Teensy CrashReport: https://github.com/ftrias/TeensyThreads/issues/42",
        text: "> 19:23:49.492 -> CrashReport:\n> 19:23:49.492 ->   A problem occurred at (system time) 19:23:35\n> 19:23:49.492 ->   Code was executing from address 0x22BA\n> 19:23:49.492 ->   CFSR: 40000\n> 19:23:49.492 -> \t(INVPC) Usage fault: invalid EXC_RETURN\n",
        regs: &[(Pc, 0x22ba), (Cfsr, 0x40000)],
        bits: &["INVPC"],
        stack: 0,
    },
    Paste {
        from: "Rust, cortex-m-rt in a panic: https://github.com/stm32-rs/stm32f1xx-hal/issues/338",
        text: "panicked at 'ExceptionFrame {\n    r0: 0xfffffffe,\n    r1: 0x00000002,\n    r2: 0x003d0900,\n    r3: 0x20004ee4,\n    r12: 0x00000000,\n    lr: 0x08001e05,\n    pc: 0x080026ee,\n    xpsr: 0x41000000,\n}', src/main.rs:169:5\n",
        regs: &[(R(0), 0xffff_fffe), (R(1), 2), (R(2), 0x003d_0900), (R(3), 0x2000_4ee4), (R(12), 0), (Lr, 0x0800_1e05), (Pc, 0x0800_26ee), (Xpsr, 0x4100_0000)],
        bits: &[],
        stack: 0,
    },
    Paste {
        from: "GDB without a plugin, print/x *ef: https://docs.rust-embedded.org/discovery-mb2/09-registers/bad-address.html",
        text: "(gdb) print/x *ef\n$1 = cortex_m_rt::ExceptionFrame {\n  r0: 0x5000a784,\n  r1: 0x3,\n  r2: 0x2001ff24,\n  r3: 0x0,\n  r12: 0x1,\n  lr: 0x4403,\n  pc: 0x43ea,\n  xpsr: 0x1000000\n}\n",
        regs: &[(R(0), 0x5000_a784), (R(1), 3), (R(2), 0x2001_ff24), (R(3), 0), (R(12), 1), (Lr, 0x4403), (Pc, 0x43ea), (Xpsr, 0x0100_0000)],
        bits: &[],
        stack: 0,
    },
    Paste {
        from: "GDB with PyCortexMDebug, in decimal and with a minus: https://github.com/ARMmbed/mbed-os/issues/11140",
        text: "Registers in SCB:\n        CPUID:                 1091551809  CPUID base register\n        ICSR:                           3  Interrupt control and state register\n        VTOR:                   536870912  Vector table offset register\n        AIRCR:                 -100334848  Application interrupt and reset control register\n        SHCRS:                        128  System handler control and state register\n        CFSR_UFSR_BFSR_MMFSR:         130  Configurable fault status register\n        HFSR:                  1073741824  Hard fault status register\n        MMFAR:                         72  Memory management fault address register\n        BFAR:                  -536809992  Bus fault address register\n        AFSR:                           0  Auxiliary fault status register\n",
        regs: &[(Cfsr, 0x82), (Hfsr, 0x4000_0000), (Mmfar, 0x48), (Bfar, 0xe000_edf8)],
        bits: &["DACCVIOL", "MMARVALID", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "GDB with GEF: https://github.com/hugsy/gef/issues/320",
        text: "$r8   : 0x3         →  0x0049bd20  →  0x0049bd20\n$r9   : 0x1283      →  0x80f40394  →  0x00000000  →  0x20020000\n$r12  : 0x7ff       →  0x750e02eb  →  0x00000000\n$sp   : 0x2001ff48  →  0x40012200  →  0x0000000c\n$lr   : 0x8001d33   →  0x204f2f4c  →  0x204f2f4c\n$pc   : 0x800239c   →  0x4770b002  →  0x4770b002\n$xpsr : [NEGATIVE zero carry overflow interrupt fast THUMB]\n0x2001ff48│+0x00: 0x40012200  →  0x0000000c  →  0x08004a0d\n0x2001ff4c│+0x04: 0x000000f2  →  0x4a0d0800\n0x2001ff64│+0x1c: 0x080020b9  →  0x0cf06f68\n",
        regs: &[(R(8), 3), (R(9), 0x1283), (R(12), 0x7ff), (Sp, 0x2001_ff48), (Lr, 0x0800_1d33), (Pc, 0x0800_239c)],
        bits: &[],
        stack: 2,
    },
    Paste {
        from: "Segger J-Link Commander: https://github.com/openthread/openthread/issues/8336",
        text: "PC = 00000610, CycleCnt = 819F8993\nR0 = 7FFFFFF5, R1 = 20000060, R2 = 00000009, R3 = 00000001\nR4 = 80000000, R5 = 20000060, R6 = 04404400, R7 = 7FFFFFF5\nR8 = 20000060, R9 = 20000150, R10= 00000010, R11= 20000150\nR12= A5A5A5A5\nSP(R13)= 1FFFFFD8, MSP= 1FFFFFD8, PSP= 20001F38, R14(LR) = FFFFFFF1\nXPSR = 81000003: APSR = Nzcvq, EPSR = 01000000, IPSR = 003 (HardFault)\nCFBP = 00000000, CONTROL = 00, FAULTMASK = 00, BASEPRI = 00, PRIMASK = 00\n\nFPS0 = 00000000, FPS1 = 00000000, FPS2 = 00000000, FPS3 = 00000000\n",
        regs: &[(Pc, 0x610), (R(0), 0x7fff_fff5), (R(1), 0x2000_0060), (R(2), 9), (R(3), 1), (R(4), 0x8000_0000), (R(5), 0x2000_0060), (R(6), 0x0440_4400), (R(7), 0x7fff_fff5), (R(8), 0x2000_0060), (R(9), 0x2000_0150), (R(10), 0x10), (R(11), 0x2000_0150), (R(12), 0xa5a5_a5a5), (Sp, 0x1fff_ffd8), (Lr, 0xffff_fff1), (ExcReturn, 0xffff_fff1), (Xpsr, 0x8100_0003)],
        bits: &[],
        stack: 0,
    },
    Paste {
        from: "IAR, the window of a fault: https://github.com/tensorflow/tflite-micro/issues/2777",
        text: "HardFalut exception The processor has escalated a configurable priority exception to HardFault    An instruction executed with an invalid EPSR.T or EPSR.IT field (CFSR.INVSTATE). Exception occurred at PC = 0x0, LR = 0x105cc095\n",
        regs: &[(Cfsr, 0x20000), (Pc, 0), (Lr, 0x105c_c095)],
        bits: &["INVSTATE"],
        stack: 0,
    },
    Paste {
        from: "probe-rs: https://github.com/embassy-rs/embassy/issues/7133",
        text: "Firmware exited unexpectedly: Exception\nCore 0\n    Frame 0: HardFault_ @ 0x2dea\n        /home/jue/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/cortex-m-rt-0.7.7/src/lib.rs:1146:1\n    Frame 1: HardFault <Cause: Escalated BusFault (Precise data access error) at location: 0x48000008> @ 0x10ae\n    Frame 2: write_volatile<nrf_pac::inner::grtc::regs::Active> @ 0x10ae inline\n        /home/jue/.rustup/toolchains/1.92-x86_64-unknown-linux-gnu/lib/rustlib/src/rust/library/core/src/ptr/mod.rs:2205:9\n",
        regs: &[(Cfsr, 0x8200), (Hfsr, 0x4000_0000), (Bfar, 0x4800_0008), (Pc, 0x10ae)],
        bits: &["PRECISERR", "BFARVALID", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "probe-rs, no address: https://github.com/timohueser/OpenBikeComputer/issues/677",
        text: "Firmware exited unexpectedly: Exception\nCore 0\n    Frame 0: HardFault_ @ 0x000bb6fe   (cortex-m-rt 0.7.5 lib.rs:1103)\n    Frame 1: HardFault <Cause: Escalated BusFault (Instruction prefetch)> @ 0x889d1e48\n    Frame 2: defmt_rtt::BUFFER @ 0x889d1e48> @ 0x00000000889d1e48\n    Frame 3: MPSL_IRQ_RTC0_Handler @ 0x000b8890\n",
        regs: &[(Cfsr, 0x100), (Hfsr, 0x4000_0000), (Pc, 0x889d_1e48)],
        bits: &["IBUSERR", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "OpenOCD: https://github.com/OpenNuvoton/M480BSP/issues/42",
        text: "target halted due to debug-request, current mode: Handler HardFault\nxPSR: 0x01000003 pc: 0xfffffffe msp: 0xffffffd8\n",
        regs: &[(Xpsr, 0x0100_0003), (Pc, 0xffff_fffe)],
        bits: &[],
        stack: 0,
    },
    Paste {
        from: "by hand, with a space in the number: https://community.st.com/t5/stm32-mcus-products/how-to-diagnose-a-hard-fault-exception-on-stm32f407igt/td-p/708788",
        text: "Readout of the registers in this Hard Fault while loop are:\nHFSR=0x4000 0000\nCFSR=0x8200\nBFAR=0x2002 0000\n",
        regs: &[(Hfsr, 0x4000_0000), (Cfsr, 0x8200), (Bfar, 0x2002_0000)],
        bits: &["PRECISERR", "BFARVALID", "FORCED"],
        stack: 0,
    },
    Paste {
        from: "nRF5 SDK: https://github.com/qhflex/ble_app_hrs_freertos/issues/1",
        text: "<error> hardfault: HARD FAULT at 0x0002764A\n<error> hardfault:   R0:  0xFFFFFFFF  R1:  0x20007630  R2:  0x00000000  R3:  0x00000000\n<error> hardfault:   R12: 0x00000028  LR:  0x00032667  PSR: 0x61000000\n<error> hardfault: Cause: Data bus error (PC value stacked for the exception return points to the instruction that caused the fault).\n<error> hardfault: Bus Fault Address: 0xFFFFFFFF\n",
        regs: &[(Pc, 0x2764a), (R(0), 0xffff_ffff), (R(1), 0x2000_7630), (R(2), 0), (R(3), 0), (R(12), 0x28), (Lr, 0x32667), (Xpsr, 0x6100_0000), (Cfsr, 0x8200), (Bfar, 0xffff_ffff)],
        bits: &["PRECISERR", "BFARVALID"],
        stack: 0,
    },
    Paste {
        from: "nRF5 SDK: https://devzone.nordicsemi.com/f/nordic-q-a/61841/hardfault-at-0x00000000",
        text: "<error> hardfault: HARD FAULT at 0x00000000\n<error> hardfault:   R0:  0x2003FD24  R1:  0x2000AD2C  R2:  0x00000000  R3:  0x0003622C\n<error> hardfault:   R12: 0x2003FCDC  LR:  0x00032C2B  PSR: 0x20000026\n<error> hardfault: Cause: The processor has attempted to execute an instruction that makes illegal use of the EPSR.\n",
        regs: &[(Pc, 0), (R(0), 0x2003_fd24), (R(1), 0x2000_ad2c), (R(2), 0), (R(3), 0x3622c), (R(12), 0x2003_fcdc), (Lr, 0x32c2b), (Xpsr, 0x2000_0026), (Cfsr, 0x20000)],
        bits: &["INVSTATE"],
        stack: 0,
    },
    Paste {
        from: "nRF5 SDK, in a handler: https://devzone.nordicsemi.com/f/nordic-q-a/78219/firmware-crashes-hardfault-when-code-includes-ble_radio_notification_init/323352",
        text: "[19:18:40.550] <error>: HARD FAULT at 0x002D082C\n[19:18:40.550] <error>:   R0:  0x40020514  R1:  0x00000001  R2:  0x4000B000  R3:  0x00000000\n[19:18:40.550] <error>:   R12: 0x00000000  LR:  0xFFFFFFED  PSR: 0x810F0025\n[19:18:40.550] <error>: Cause: Instruction bus error.\n",
        regs: &[(Pc, 0x002d_082c), (R(0), 0x4002_0514), (R(1), 1), (R(2), 0x4000_b000), (R(3), 0), (R(12), 0), (Lr, 0xffff_ffed), (Xpsr, 0x810f_0025), (Cfsr, 0x100)],
        bits: &["IBUSERR"],
        stack: 0,
    },
    Paste {
        from: "CmBacktrace on an Arduino: https://github.com/janelia-arduino/TMC2209/issues/97",
        text: "  addr: 20007ef4    data: 00007b4f\n  addr: 20007ef8    data: 00007b45\n  addr: 20007efc    data: 00002599\n====================================\n=================== Registers information ====================\n  R0 : 064770be  R1 : e000e100  R2 : 000006e9  R3 : 056a1a10\n  R12: 00000001  LR : 00004483  PC : 00004c76  PSR: 01000000\n==============================================================\nBus fault is caused by precise data access violation\nThe bus fault occurred address is 056a1a30\n",
        regs: &[(R(0), 0x0647_70be), (R(1), 0xe000_e100), (R(2), 0x6e9), (R(3), 0x056a_1a10), (R(12), 1), (Lr, 0x4483), (Pc, 0x4c76), (Xpsr, 0x0100_0000), (Cfsr, 0x8200), (Bfar, 0x056a_1a30)],
        bits: &["PRECISERR", "BFARVALID"],
        stack: 3,
    },
    Paste {
        from: "CmBacktrace with an overflow: https://github.com/armink/EasyFlash/issues/158",
        text: "Firmware name: WWJ, hardware version: v1, software version: v76\nFault on thread defaultTask\nstack_pointer: 0x20008510, stack_start_addr: 0x200082b8, stack_end_addr: 0x200082b8\nError: Thread stack(20008510) was overflow\n===== Thread stack information =====\n====================================\n=================== Registers information ====================\n  R0 : 20010000  R1 : 20004744  R2 : 00001620  R3 : 00000007\n  R12: 00000010  LR : 0800e22f  PC : 0800a4ba  PSR: 61000000\n==============================================================\nBus fault is caused by precise data access violation\nThe bus fault occurred address is 20010000\nDump call stack has an error\n",
        regs: &[(R(0), 0x2001_0000), (R(1), 0x2000_4744), (R(2), 0x1620), (R(3), 7), (R(12), 0x10), (Lr, 0x0800_e22f), (Pc, 0x0800_a4ba), (Xpsr, 0x6100_0000), (Cfsr, 0x8200), (Bfar, 0x2001_0000)],
        bits: &["PRECISERR", "BFARVALID"],
        stack: 0,
    },
    Paste {
        from: "RT-Thread: https://github.com/mysterywolf/rt_vsnprintf_full/issues/6",
        text: " pc: 0x20001f60\nhard fault on thread: \n\nbus fault:\nSCB_CFSR_BFSR:0x82 PRECISERR SCB->BFAR:23232323\nusage fault:\nSCB_CFSR_UFSR:0x02 INVSTATE \n",
        regs: &[(Pc, 0x2000_1f60), (Bfsr, 0x82), (Ufsr, 2), (Cfsr, 0x28200), (Bfar, 0x2323_2323)],
        bits: &["PRECISERR", "BFARVALID", "INVSTATE"],
        stack: 0,
    },
    Paste {
        from: "RT-Thread: https://github.com/RT-Thread/rt-thread/issues/11133",
        text: "hard fault on handler\nusage fault: SCB_CFSR_UFSR:0x02 INVSTATE \npc: 0x20002cb4\n",
        regs: &[(Pc, 0x2000_2cb4), (Ufsr, 2), (Cfsr, 0x20000)],
        bits: &["INVSTATE"],
        stack: 0,
    },
];

fn bits(c: &Crash) -> Vec<&'static str> {
    look(c, None, Some(Arch::V8Main), &[]).bits.iter().map(|b| b.name).collect()
}

#[test]
fn each_paste_is_read_as_a_person_reads_it() {
    let mut wrong = vec![];
    for p in ALL {
        let c = read(p.text);
        let mut want: Vec<(Reg, u32)> = p.regs.to_vec();
        want.sort();
        let got: Vec<(Reg, u32)> = c.regs.iter().map(|(r, v)| (*r, *v)).collect();
        let show = |v: &[(Reg, u32)]| v.iter().map(|(r, v)| format!("{}={v:#x}", r.name())).collect::<Vec<_>>().join(" ");
        if got != want {
            let (extra, less): (Vec<_>, Vec<_>) = (got.iter().filter(|x| !want.contains(x)).copied().collect(), want.iter().filter(|x| !got.contains(x)).copied().collect());
            wrong.push(format!("{}\n    read and not there: {}\n    there and not read: {}\n    notes: {:?}", p.from, show(&extra), show(&less), c.notes));
        }
        if bits(&c) != p.bits || c.stack.len() != p.stack {
            wrong.push(format!("{}\n    bits {:?}, a person {:?}; {} words of the stack, a person {}", p.from, bits(&c), p.bits, c.stack.len(), p.stack));
        }
        // Nothing contradicts itself in these texts.
        if let Some(n) = c.notes.iter().find(|n| n.contains("One of the two is wrong") || n.contains("more than one value")) {
            wrong.push(format!("{}\n    {n}", p.from));
        }
    }
    assert!(ALL.len() >= 32);
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), ALL.len(), wrong.join("\n"));
}

/// The nRF5 paste has PSR 0x810F0025. Its lowest nine bits are 0x25 = 37, and 37 - 16 = 21: the handler of IRQ21 was running,
/// so the fault came from handler mode. The LR beside it, 0xFFFFFFED, is "Thread mode, Process, Extended" in table B1-9 of
/// Arm DDI 0403E.b (B1.5.8), so it cannot be the EXC_RETURN of that fault, which would be 0xFFFFFFF1 or 0xFFFFFFE1
/// ("Handler mode, Main"). It is the one of IRQ21, which had interrupted a task.
#[test]
fn a_fault_in_a_handler_is_never_said_to_come_from_thread_mode() {
    let said = |p: &Paste| {
        let a = look(&read(p.text), None, Some(Arch::V7), &[]);
        [a.line].into_iter().chain(a.remarks).chain(a.warns).chain(a.missing).collect::<Vec<_>>().join("\n")
    };
    let nrf = ALL.iter().find(|p| p.from.starts_with("nRF5 SDK, in a handler")).unwrap();
    let t = said(nrf);
    assert!(t.contains("The fault came from handler mode, and the exception frame is on the main stack (MSP)."), "{t}");
    assert!(t.contains("the handler of interrupt 21 (IRQ21) was running") && t.contains("The fault's own EXC_RETURN is not printed."), "{t}");
    // Every paste whose saved xPSR has the number of a handler that is no fault handler.
    let in_a_handler: Vec<&Paste> = ALL.iter().filter(|p| read(p.text).get(Xpsr).is_some_and(|x| !matches!(x & 0x1ff, 0 | 3..=7))).collect();
    assert!(in_a_handler.len() >= 3, "{}", in_a_handler.len());
    for p in in_a_handler {
        let t = said(p);
        assert!(!t.contains("thread mode"), "{}: {t}", p.from);
    }
    // What the pastes say by name, or show from inside HardFault, is as it was.
    let named: Vec<(&str, u32)> = ALL.iter().filter_map(|p| Some((p.from.split(':').next()?, read(p.text).get(ExcReturn)?))).collect();
    assert_eq!(named, [("RIOT", 0xffff_fff1), ("Trusted Firmware-M", 0xffff_ffbd), ("PX4", 0xffff_ffe9), ("NuttX", 0xffff_ffe9), ("Segger J-Link Commander", 0xffff_fff1)]);
}

/// `svd/x SCB CFSR_UFSR_BFSR_MMFSR` by the code of the plugin (bnahill/PyCortexMDebug, cmdebug/svd_gdb.py): each field
/// with "0x" and its digits. No public paste of a whole list was found.
#[test]
fn a_whole_list_of_fields_sets_only_what_is_set() {
    const FIELDS: &[&str] = &["IACCVIOL", "DACCVIOL", "MUNSTKERR", "MSTKERR", "MLSPERR", "MMARVALID", "IBUSERR", "PRECISERR", "IMPRECISERR", "UNSTKERR", "STKERR", "LSPERR", "BFARVALID", "UNDEFINSTR", "INVSTATE", "INVPC", "NOCP", "UNALIGNED", "DIVBYZERO"];
    let list = |zero: &str, one: &str| format!("(gdb) svd/x SCB CFSR_UFSR_BFSR_MMFSR\nFields in SCB CFSR_UFSR_BFSR_MMFSR:\n{}", FIELDS.iter().map(|f| format!("\t{f}: {}  What it is for\n", if ["PRECISERR", "BFARVALID"].contains(f) { one } else { zero })).collect::<String>());
    for (zero, one) in [("0x0", "0x1"), ("0", "1"), ("0b0", "0b1"), ("false", "true"), ("no", "yes"), ("clear", "set"), ("(bit 9): 0", "(bit 9): 1"), ("[9] = 0x0", "[9] = 0x1"), ("is not set", "is set"), ("| 0 |", "| 1 |"), ("-> 0", "-> 1")] {
        let c = read(&list(zero, one));
        assert_eq!(c.get(Cfsr), Some(0x8200), "{zero}: {:?}", c.notes);
        let c = read(&format!("CFSR = 0x00008200\n{}", list(zero, one)));
        assert!(c.notes.is_empty(), "{zero}: {:?}", c.notes);
    }
}

/// Bits as fields of JSON and of a table with commas.
#[test]
fn a_bit_that_is_0_behind_a_quote_or_a_comma_is_not_set() {
    for text in ["{\"IACCVIOL\": 0, \"DACCVIOL\": 0, \"IBUSERR\": 0, \"PRECISERR\": 1, \"BFARVALID\": 1, \"DIVBYZERO\": 0}", "{\"IACCVIOL\": false, \"PRECISERR\": true, \"BFARVALID\": true, \"DIVBYZERO\": false}", "IACCVIOL,0\nPRECISERR,1\nBFARVALID,1\nDIVBYZERO,0", "PRECISERR, BFARVALID"] {
        assert_eq!(read(text).get(Cfsr), Some(0x8200), "{text}");
    }
}

#[test]
fn a_return_address_is_not_taken_for_the_pc_when_it_can_be_lr() {
    for text in ["CFSR: 0x00008200\nPC: 0x08000050\nReturn address (LR): 0x08000077", "Return address [R14] = 0x08000077\nCFSR: 0x00008200\nPC: 0x08000050"] {
        let c = read(text);
        assert_eq!((c.get(Lr), c.get(Pc), c.notes.len()), (Some(0x0800_0077), Some(0x0800_0050), 0), "{text}: {:?}", c.notes);
    }
    for text in ["PC: 0x08000050\nReturn address: 0x08000077", "Return address: 0x08000077\nPC: 0x08000050"] {
        let c = read(text);
        assert_eq!((c.get(Lr), c.get(Pc)), (None, Some(0x0800_0050)), "{text}");
        assert!(c.notes.iter().any(|n| n.contains("0x08000077") && n.contains("lr")), "{:?}", c.notes);
    }
}

#[test]
fn registers_beside_a_build_id_are_read() {
    for text in ["{\"build_id\":\"5e1f0c0de0fa\",\"cfsr\":\"0x00008200\",\"pc\":\"0x08000050\",\"lr\":\"0x08000077\"}", "cfsr=0x8200 build id 5e1f0c0de0fa pc=0x08000050 lr=0x08000077", "cfsr=0x8200 pc=0x08000050 lr=0x08000077 build-id: 5E1F0C0DE0FA"] {
        let c = read(text);
        assert_eq!((c.build_id.as_str(), c.get(Cfsr), c.get(Pc), c.get(Lr)), ("5e1f0c0de0fa", Some(0x8200), Some(0x0800_0050), Some(0x0800_0077)), "{text}");
    }
}

/// GDB answers "$1 = ..." on the line after the question.
#[test]
fn an_answer_of_gdb_belongs_to_its_question() {
    let c = read("(gdb) p/x SCB->CFSR\n$1 = 0x82\n(gdb) p/x $lr\n$2 = 0xfffffffd\n(gdb) p/x foo\n$3 = 0x77\n");
    assert_eq!((c.get(Cfsr), c.get(ExcReturn)), (Some(0x82), Some(0xffff_fffd)));
    assert_eq!(c.unused, ["$3 = 0x77"]);
    // The two commands of the guide.
    let c = read("x/5xw 0xE000ED28\n0xe000ed28:\t0x00008200\t0x40000000\t0x00000000\t0x706d6574\n0xe000ed38:\t0x706d6574\n");
    assert_eq!((c.get(Cfsr), c.get(Hfsr), c.get(Mmfar), c.get(Bfar)), (Some(0x8200), Some(0x4000_0000), Some(0x706d_6574), Some(0x706d_6574)));
}

/// The nRF5 SDK has one sentence for two bits: hardfault_implementation.c of SDK 17.1.0, `cfsr_msgs[0]` and `[16]`.
#[test]
fn a_sentence_that_stands_for_two_bits_is_not_guessed() {
    let c = read("HARD FAULT at 0x00001234\nCause: The processor has attempted to execute an undefined instruction.\n");
    assert_eq!((c.get(Pc), c.get(Cfsr)), (Some(0x1234), None));
    assert!(c.notes.iter().any(|n| n.contains("IACCVIOL") && n.contains("UNDEFINSTR")), "{:?}", c.notes);
}

/// Every sentence that the two libraries can write, by their code: cmb_en_US.h, and hardfault_implementation.c of SDK
/// 17.1.0, where the place in the list is the bit of CFSR.
#[test]
fn every_sentence_of_the_two_libraries_means_its_bit() {
    for (said, bit) in [
        ("Memory management fault is caused by instruction access violation", 0), ("Memory management fault is caused by data access violation", 1), ("Memory management fault is caused by unstacking error", 3), ("Memory management fault is caused by stacking error", 4), ("Memory management fault is caused by floating-point lazy state preservation", 5),
        ("Bus fault is caused by instruction access violation", 8), ("Bus fault is caused by precise data access violation", 9), ("Bus fault is caused by imprecise data access violation", 10), ("Bus fault is caused by unstacking error", 11), ("Bus fault is caused by stacking error", 12), ("Bus fault is caused by floating-point lazy state preservation", 13),
        ("Usage fault is caused by attempts to execute an undefined instruction", 16), ("Usage fault is caused by attempts to switch to an invalid state (e.g., ARM)", 17), ("Usage fault is caused by attempts to do an exception with a bad value in the EXC_RETURN number", 18), ("Usage fault is caused by attempts to execute a coprocessor instruction", 19),
        ("Usage fault is caused by indicates that a stack overflow (hardware check) has taken place", 20), ("Usage fault is caused by indicates that an unaligned access fault has taken place", 24), ("Usage fault is caused by Indicates a divide by zero has taken place (can be set only if DIV_0_TRP is set)", 25),
        ("Cause: The processor attempted a load or store at a location that does not permit the operation.", 1), ("Cause: Unstack for an exception return has caused one or more access violations.", 3), ("Cause: Stacking for an exception entry has caused one or more access violations.", 4), ("Cause: A MemManage fault occurred during floating-point lazy state preservation.", 5),
        ("Cause: Instruction bus error.", 8), ("Cause: Data bus error (PC value stacked for the exception return points to the instruction that caused the fault).", 9), ("Cause: Data bus error (return address in the stack frame is not related to the instruction that caused the error).", 10), ("Cause: Unstack for an exception return has caused one or more BusFaults.", 11), ("Cause: Stacking for an exception entry has caused one or more BusFaults.", 12), ("Cause: A bus fault occurred during floating-point lazy state preservation.", 13),
        ("Cause: The processor has attempted to execute an instruction that makes illegal use of the EPSR.", 17), ("Cause: The processor has attempted an illegal load of EXC_RETURN to the PC, as a result of an invalid context, or an invalid EXC_RETURN value.", 18), ("Cause: The processor has attempted to access a coprocessor.", 19), ("Cause: The processor has made an unaligned memory access.", 24), ("Cause: The processor has executed an SDIV or UDIV instruction with a divisor of 0.", 25),
    ] {
        assert_eq!(read(said).get(Cfsr), Some(1 << bit), "{said}");
    }
    assert_eq!(read("Hard fault is caused by failed vector fetch").get(Hfsr), Some(2));
    assert_eq!(read("Cause: BusFault on a vector table read during exception processing.").get(Hfsr), Some(2));
}

/// Numbers without 0x are said too when nobody used them.
#[test]
fn every_line_with_a_number_that_was_not_used_is_said() {
    assert_eq!(read("flags 2000ab10\nx = 0x82\nnothing here\npc 0x100").unused, ["flags 2000ab10", "x = 0x82"]);
}

#[test]
fn a_comment_behind_a_name_is_no_name() {
    for text in ["CFSR: 0x00008200\nLR (return address): 0x08000077\nPC: 0x08000050\n", "CFSR: 0x00008200\nlr return address = 0x08000077\npc = 0x08000050", "cfsr 0x8200\nR14 [return address] 0x08000077\nR15 0x08000050", "CFSR (0xE000ED28): 0x00008200\nLR (R14, link register) = 0x08000077\nPC (program counter) = 0x08000050"] {
        let c = read(text);
        assert_eq!((c.get(Lr), c.get(Pc), c.get(Cfsr)), (Some(0x0800_0077), Some(0x0800_0050), Some(0x8200)), "{text}");
        assert!(c.notes.is_empty(), "{:?}", c.notes);
    }
    // The saved one counts, and the other is named.
    let c = read("pc 0x08000100\nstacked_pc = 0x08000050\n");
    assert_eq!(c.get(Pc), Some(0x0800_0050));
    assert!(c.notes.iter().any(|n| n.contains("0x08000100")), "{:?}", c.notes);
    let c = read("stacked_pc = 0x08000050\npc 0x08000100\n");
    assert!(c.get(Pc) == Some(0x0800_0050) && c.notes.iter().any(|n| n.contains("0x08000100")), "{:?}", c.notes);
}

#[test]
fn a_number_that_can_be_decimal_is_not_taken_as_hexadecimal() {
    // 33554432 is DIVBYZERO in decimal, and 0x33554432 has bits that do not exist.
    for (text, both) in [("cfsr = 33554432", ["0x33554432", "0x02000000"]), ("cfsr = 16777216", ["0x16777216", "0x01000000"])] {
        let c = read(text);
        assert_eq!(c.get(Cfsr), None, "{text}");
        assert!(both.iter().all(|b| c.notes.iter().any(|n| n.contains(b))), "{:?}", c.notes);
    }
    // More than eight digits, or a minus, can only be decimal. Then the others beside it are too.
    let c = read("(gdb) info locals\ncfsr = 33554432\nhfsr = 1073741824\nbfar = -536809992\n");
    assert_eq!((c.get(Cfsr), c.get(Hfsr), c.get(Bfar)), (Some(0x0200_0000), Some(0x4000_0000), Some(0xe000_edf8)));
    // A letter or a zero in front says that the dump is hexadecimal.
    assert_eq!(read("LR 10F2D\nCFSR 8200\nHFSR 40000000").get(Cfsr), Some(0x8200));
    assert_eq!(read("xPSR: 41000000").get(Xpsr), Some(0x4100_0000));
    // Both in one text: neither is believed.
    assert_eq!(read("lr = 10f2d\nhfsr = 1073741824\ncfsr = 8200").get(Cfsr), None);
    // GDB writes a register twice, in both ways.
    let c = read("lr             0x1234              4660\nr1             0x5678              22136\npc 0x8000050 0x8000050 <temperature+16>\n");
    assert_eq!((c.get(Lr), c.get(R(1)), c.get(Pc)), (Some(0x1234), Some(0x5678), Some(0x0800_0050)));
}

/// The fields of an Xtensa or RISC-V chip have names such as PC too. https://docs.espressif.com, "Fatal Errors".
#[test]
fn the_crash_of_another_processor_is_not_read_as_one_of_a_cortex_m() {
    for text in ["Guru Meditation Error: Core  0 panic'ed (LoadProhibited). Exception was unhandled.\nCore 0 register dump:\nPC      : 0x400e14ed  PS      : 0x00060030  A0      : 0x800d0805  A1      : 0x3ffb5030\nEXCVADDR: 0x00000000\n", "MEPC    : 0x420048b4  RA      : 0x420048b4  SP      : 0x3fc8f2f0\nMCAUSE  : 0x00000007\n"] {
        let c = read(text);
        assert!(c.is_empty() && c.notes.iter().any(|n| n.contains("not from a Cortex-M")), "{c:?}");
    }
}

/// 4 MB on one line, without and with "<": it took minutes.
#[test]
fn one_long_line_is_read_in_time() {
    for part in ["{\"a\": 1, \"b\": [2, 3]}, ", "<", "0x12345678 ", "(", "cfsr "] {
        let text = part.repeat((4 << 20) / part.len());
        let begun = std::time::Instant::now();
        read(&text);
        assert!(begun.elapsed().as_secs() < 10, "{part}: {:?}", begun.elapsed());
    }
}

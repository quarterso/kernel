//! Review of main (audit-a): crash decoding.

use kernel::crash::look;
use kernel::crash::read::{Reg, read};

/// The nRF5 SDK prints the stacked frame ("HARD FAULT at" is the stacked pc, LR the stacked lr). Here the fault happened
/// inside an interrupt handler (stacked xPSR 0x810F0025, IPSR 37 = IRQ 21), so the stacked lr 0xFFFFFFED is the EXC_RETURN
/// of that interrupt, not of this fault. The fault came from handler mode, on MSP (DDI 0403E.e, B1.5.8): reading the
/// stacked lr as the fault's EXC_RETURN says "thread mode, process stack", which is wrong.
/// Same text as tests/pastes.rs, "nRF5 SDK, in a handler".
#[test]
fn a_stacked_lr_is_not_the_exc_return_of_this_fault() {
    let text = "[19:18:40.550] <error>: HARD FAULT at 0x002D082C\n[19:18:40.550] <error>:   R0:  0x40020514  R1:  0x00000001  R2:  0x4000B000  R3:  0x00000000\n[19:18:40.550] <error>:   R12: 0x00000000  LR:  0xFFFFFFED  PSR: 0x810F0025\n[19:18:40.550] <error>: Cause: Instruction bus error.\n";
    let c = read(text);
    assert_eq!(c.get(Reg::Lr), Some(0xffff_ffed));
    assert!(c.saved, "HARD FAULT at is the stacked pc");
    let a = look(&c, None, None, &[]);
    let said = a.remarks.iter().chain(&a.warns).cloned().collect::<Vec<_>>().join("\n");
    assert!(said.contains("interrupt 21"), "{said}");
    assert!(!said.contains("came from thread mode"), "the fault came from IRQ 21, a handler, yet the page says:\n{said}");
    assert_ne!(c.get(Reg::ExcReturn), Some(0xffff_ffed));
}

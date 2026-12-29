#!/bin/sh
# The fault handler run for real, on QEMU's Cortex-M4 board mps2-an386 (RAM at 0x20000000): the firmware runs an undefined
# instruction in crash_here, the handler keeps the registers, resets, and the next boot prints the record through
# semihosting. kernel-cli fault-record must then name crash_here and UNDEFINSTR. Needs arm-none-eabi-gcc and
# qemu-system-arm, which the closed test room has not, so this is run by hand: fault_qemu.sh KERNEL_CLI [QEMU]
set -eu
cli=$(readlink -f "$1"); qemu=${2:-qemu-system-arm}
d=$(mktemp -d); trap 'rm -rf "$d"' EXIT; cd "$d"
"$cli" fault-handler --core cortex-m4 --ram 0x20000000:64KiB --out h > /dev/null
cat > fw.c <<'C'
#include "h/fault_record.h"
extern void HardFault_Handler(void), MemManage_Handler(void), BusFault_Handler(void), UsageFault_Handler(void);
static int semi(int op, const void *arg)
{
    register int r0 __asm("r0") = op;
    register const void *r1 __asm("r1") = arg;
    __asm volatile("bkpt 0xab" : "+r"(r0) : "r"(r1) : "memory");
    return r0;
}
static void put(char c) { semi(3, &c); }
__attribute__((noinline)) void crash_here(void) { __asm volatile("nop\nudf #0"); }
void Reset_Handler(void)
{
    *(volatile unsigned *)0xE000ED24u |= 1u << 18; /* usage faults to their own handler */
    if (kf_take(put))
        semi(0x18, (const void *)0x20026); /* leave QEMU */
    crash_here();
    for (;;) {
    }
}
__attribute__((section(".isr_vector"), used)) void (*const vectors[16])(void) = {
    (void (*)(void))0x20010000, Reset_Handler, Reset_Handler, HardFault_Handler, MemManage_Handler, BusFault_Handler, UsageFault_Handler,
};
C
cat > m.ld <<'LD'
ENTRY(Reset_Handler)
MEMORY { FLASH (rx) : ORIGIN = 0, LENGTH = 256K
 RAM (xrw) : ORIGIN = 0x20000000, LENGTH = 64K }
SECTIONS {
 .text : { KEEP(*(.isr_vector)) *(.text*) *(.rodata*) } > FLASH
 .data : { *(.data*) } > RAM AT > FLASH
 .bss : { *(.bss*) } > RAM
 .noinit (NOLOAD) : { . = ALIGN(32); KEEP(*(.noinit.kfault)) } > RAM
}
LD
arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -O1 -g -Wall -Werror -ffreestanding -nostdlib -Ih -Tm.ld fw.c h/fault_record.c h/fault_handler.c -lgcc -o fw.elf
timeout 20 "$qemu" -M mps2-an386 -nographic -monitor none -serial none -semihosting-config enable=on,target=native -kernel fw.elf > board.log 2>&1 || true
cat board.log
code=0; "$cli" fault-record board.log --elf fw.elf > said.txt || code=$?
cat said.txt
[ "$code" = 3 ] && grep -q 'in crash_here + 0x2' said.txt && grep -q UNDEFINSTR said.txt && echo QEMU-PASS

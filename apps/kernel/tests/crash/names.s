@ A vector table as chip makers write it: every handler that nobody wrote is a weak name for one loop, without a size.
    .syntax unified
    .cpu cortex-m4
    .thumb
    .section .vectors, "a", %progbits
    .word 0x20001000, Reset_Handler, Default_Handler
    .text
    .globl Reset_Handler
    .type Reset_Handler, %function
Reset_Handler:
    bl main
    b Reset_Handler
    .size Reset_Handler, . - Reset_Handler
    .globl Default_Handler
    .type Default_Handler, %function
Default_Handler:
    b Default_Handler
    .macro handler name
    .weak \name
    .thumb_set \name, Default_Handler
    .endm
    handler ADC_Handler
    handler SysTick_Handler
    handler WDT_Handler
    .globl main
    .type main, %function
main:
    bx lr
    .size main, . - main

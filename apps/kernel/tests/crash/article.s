@ The places of the worked examples in "How to debug a HardFault on an ARM Cortex-M MCU",
@ https://interrupt.memfault.com/blog/cortex-m-fault-debug: the same functions at the same addresses, and the lines of
@ main.c that the article gives for them. Only the addresses, the names and the line numbers are from there.
@ The article was made from two builds: in the first one prvQueuePingTask begins at 0x160, in the second at 0x164.
    .syntax unified
    .cpu cortex-m4
    .fpu fpv4-sp-d16
    .thumb
    .file 1 "cortex-m-fault-debug" "main.c"
    .section .vectors, "a", %progbits
    .word 0x20010000, Reset_Handler
    .zero 0x68 - 8
    .text
    .macro function name
    .globl \name
    .type \name, %function
    .thumb_func
\name:
    .endm
    .macro end name
    .size \name, . - \name
    .endm
    .org 0xa0 - 0x68
    function stkerr_from_psp
    .loc 1 62
    .fill 16, 2, 0xbf00
    .loc 1 68
    strb r3, [r2, r3]       @ 0xc0
    .loc 1 72
    bx lr
    end stkerr_from_psp
    .org 0xf0 - 0x68
    function bad_addr_double_word_write
    .loc 1 91
    mov.w r3, #0x30000000
    nop
    .loc 1 92
    ldr r0, [pc, #8]
    ldr r1, [pc, #12]
    strd r0, r1, [r3]       @ 0xfa
    .loc 1 93
    bx lr
    end bad_addr_double_word_write
    .balign 4
$d.1:
    .word 0x55667788, 0x11223344
    function access_disabled_coprocessor
$t.2:
    .org 0x10c - 0x68
    .loc 1 95
    nop.w
    dsb sy
    vmov r0, s0             @ 0x114
    bx lr
    end access_disabled_coprocessor
    .org 0x124 - 0x68
    function trigger_crash
    .loc 1 116
    push {r3, lr}
    .fill 9, 2, 0xbf00
    .loc 1 123
    ldr r3, [pc, #16]
    ldr r3, [r3]            @ 0x13a
    nop
    .loc 1 124
    pop {r3, pc}
    end trigger_crash
    .org 0x160 + SHIFT - 0x68
    function prvQueuePingTask
    .loc 1 150
    .fill (0x190 - 0x160) / 2, 2, 0xbf00
    .org 0x190 + SHIFT - 0x68
    .loc 1 162
    bl trigger_crash        @ returns to 0x194 or 0x198
    nop
    .loc 1 158
    b prvQueuePingTask
    end prvQueuePingTask
    .org 0x1a8 - 0x68
    function recover_from_task_fault
    .loc 1 181
    push {r3, lr}
    .loc 1 183
    bl recover_from_task_fault
    end recover_from_task_fault
    function Reset_Handler
    .loc 1 187
    b Reset_Handler
    end Reset_Handler
.Lend:
    .section .debug_abbrev, "", %progbits
    .byte 1, 0x11, 0, 0x10, 0x17, 0x11, 0x01, 0x12, 0x06, 0x03, 0x08, 0, 0, 0
    .section .debug_info, "", %progbits
    .4byte .Linfo_end - .Linfo
.Linfo:
    .2byte 4
    .4byte .debug_abbrev
    .byte 4, 1
    .4byte .debug_line
    .4byte .text
    .4byte .Lend - .text
    .asciz "main.c"
.Linfo_end:

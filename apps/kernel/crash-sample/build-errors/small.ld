MEMORY { FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 16 }
SECTIONS { .text : { *(.text*) *(.rodata*) } > FLASH }
ENTRY(main)

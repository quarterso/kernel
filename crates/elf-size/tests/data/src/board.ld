ENTRY(start)
MEMORY {
  FLASH (rx) : ORIGIN = 0x08000000, LENGTH = 64K
  RAM (rwx) : ORIGIN = 0x20000000, LENGTH = 8K
}
stack_top = ORIGIN(RAM) + LENGTH(RAM);
SECTIONS {
  .boot : { KEEP(*(.boot)) } > FLASH
  .text : { *(.text .text.*) } > FLASH
  .rodata : { *(.rodata .rodata.*) } > FLASH
  .fast : { *(.fast) . = ALIGN(16); } > RAM AT > FLASH
  .data : { *(.data .data.*) . = ALIGN(8); } > RAM AT > FLASH
  .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) } > RAM
  .stack (NOLOAD) : { . = ALIGN(8); . = . + 1024; } > RAM
  /DISCARD/ : { *(.ARM.exidx*) *(.eh_frame*) *(.note*) }
}

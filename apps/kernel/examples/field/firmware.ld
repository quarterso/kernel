/* Made-up linker script for the build gnu-i386-v1 of crates/elf-size/tests/data */
MEMORY
{
  FLASH (rx)  : ORIGIN = 0x08000000, LENGTH = 64K
  RAM   (rwx) : ORIGIN = 0x20000000, LENGTH = 8K
}
SECTIONS
{
  .boot   : { *(.boot) }            > FLASH
  .text   : { *(.text .text.*) }    > FLASH
  .rodata : { *(.rodata .rodata.*) } > FLASH
  .fast   : { *(.fast) }            > RAM AT> FLASH
  .data   : { *(.data .data.*) }    > RAM AT> FLASH
  .bss    : { *(.bss .bss.*) *(COMMON) } > RAM
  .stack  : { . = . + 1K; }         > RAM
}

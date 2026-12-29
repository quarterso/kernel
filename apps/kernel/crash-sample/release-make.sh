#!/bin/sh
# Makes release-good.elf and release-debug.elf again, with the real GNU Arm compiler (arm-none-eabi-gcc, as installed on the test computer):
#   cd apps/kernel/crash-sample && ./release-make.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
flags="-mcpu=cortex-m4 -mthumb -Os -ffreestanding -fno-pic -nostdlib -ffile-prefix-map=$here=. -Wl,--build-id=sha1 -Wl,-Ttext=0x08000000 -Wl,-e,Reset_Handler -Wl,--gc-sections"
arm-none-eabi-gcc $flags release-good.c -o release-good.elf
arm-none-eabi-gcc $flags -g release-debug.c -o release-debug.elf

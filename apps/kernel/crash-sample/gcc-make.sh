#!/bin/sh
# Makes gcc-thermometer.elf again, with the real GNU Arm compiler (14.2.1, arm-none-eabi-gcc, as installed on the test computer):
#   cd apps/kernel/crash-sample && ./gcc-make.sh
# The build ID is the linker's own (SHA-1 of the contents), so it changes with the compiler version: the tests read it from the file.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cd "$here"
arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -Os -g -ffreestanding -fno-pic -nostdlib -ffile-prefix-map="$here"=. \
  -Wl,--build-id=sha1 -Wl,-Ttext=0x08000000 -Wl,-e,Reset_Handler -Wl,--gc-sections gcc-main.c -o gcc-thermometer.elf

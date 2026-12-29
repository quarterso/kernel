#!/bin/bash
# Builds the test files again: ./make.sh <folder to build in>. Needs gcc with -m32 code, clang, GNU binutils and the
# rust-lld of a Rust toolchain. The files in this folder came from gcc 15.2.0, clang 21.1.8, GNU ld 2.46 and the
# rust-lld of Rust 1.100.0 on Ubuntu.
# What the tools say (size, nm, readelf, ld --print-memory-usage) is kept next to each program: the tests hold this
# crate against it.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
rm -rf "$1/fixtures"; mkdir -p "$1/fixtures"; cd "$1/fixtures"; cp "$here"/src/* .
lld=$(find "$(rustc --print sysroot)" -name rust-lld | head -1)
flags="-Os -ffreestanding -fcommon -fno-pic -fstack-usage -ffunction-sections -fdata-sections -fno-asynchronous-unwind-tables -g0 -fno-stack-protector"

build() { # name, version, compiler, linker
  local out=$1 v=$2 cc=$3 ld=$4
  mkdir "$out.o"
  for f in main sensor radio checksum average; do $cc $flags -DVERSION=$v -c $f.c -o "$out.o/$f.o"; done
  rm -f "$out.o/libutil.a"; (cd "$out.o" && ar rcD libutil.a checksum.o average.o)
  $ld -z max-page-size=256 -T board.ld --gc-sections -Map="$out.map" -o "$out.elf" "$out.o/main.o" "$out.o/sensor.o" "$out.o/radio.o" "$out.o/libutil.a"
  size "$out.elf" > "$out.size"; size -A -d "$out.elf" > "$out.sections"
  nm -S "$out.elf" > "$out.nm"; readelf -lW "$out.elf" > "$out.segments"
  cat "$out".o/*.su > "$out.su"
}
for v in 1 2; do
  build gnu-i386-v$v $v "gcc -m32 -fno-pie" "ld -m elf_i386 --print-memory-usage --no-warn-rwx-segments" > gnu-i386-v$v.usage
  build lld-arm-v$v $v "clang --target=thumbv7em-none-eabi" "$lld -flavor gnu"
done
build lld-mips-v1 1 "clang --target=mips-none-elf -fno-PIC -mno-abicalls -G0" "$lld -flavor gnu"  # big-endian
build gnu-x64-v1 1 "gcc -fno-pie -mcmodel=large" "ld --no-warn-rwx-segments --print-memory-usage" > gnu-x64-v1.usage  # 64 bits

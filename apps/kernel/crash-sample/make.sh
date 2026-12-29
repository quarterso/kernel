#!/bin/sh
# Makes the programs of the sample and of the tests of Kernel's page about crashes again: ./make.sh CLANG (with llvm-link beside it)
# They came from clang 23.1.6. Their SHA-256 changes with the version of clang, and then the numbers in crash.txt and in
# tests/crash.rs have to be looked at again.
set -eu
cc="${1:?the clang of LLVM, with Arm in it}"
here=$(cd "$(dirname "$0")" && pwd)
tests="$here/../tests/crash"
t=$(mktemp -d)
flags="--target=thumbv7em-none-eabi -mcpu=cortex-m4 -Os -g -ffreestanding -fno-pic -fno-unwind-tables -fno-asynchronous-unwind-tables"
link() { python3 -I "$here/link.py" "$@"; }
# The folder that stands in the debug information is a name, and not the one of the person who builds it.
cd "$here"
"$cc" $flags -gdwarf-5 -ffile-compilation-dir=thermometer -c main.c -o "$t/a.o"
link "$here/thermometer.elf" "$t/a.o" 0x08000000 5e1f0c0de0fa5e45a1b2c3d4e5f60718293a4b5c
cd "$tests"
for v in 2 3 4 5; do
  for f in gone dropped; do "$cc" $flags -gdwarf-$v -ffile-compilation-dir=dropped -emit-llvm -c $f.c -o "$t/$f.bc"; done
  "$(dirname "$cc")/llvm-link" "$t/gone.bc" "$t/dropped.bc" -o "$t/both.bc"
  "$cc" $flags -Wno-unused-command-line-argument -c "$t/both.bc" -o "$t/d$v.o"
  link "$tests/dropped-dwarf$v.elf" "$t/d$v.o" 0
done
"$cc" --target=thumbv7em-none-eabi -mcpu=cortex-m4 -c names.s -o "$t/n.o"
link "$tests/names.elf" "$t/n.o" 0x08000000
"$(dirname "$cc")/llvm-strip" --strip-all "$here/thermometer.elf" -o "$tests/stripped.elf"
for n in 1 2; do
  "$cc" --target=thumbv7em-none-eabi -mcpu=cortex-m4 -ffile-compilation-dir=article -c -Wa,-defsym,SHIFT=$(((n - 1) * 4)) article.s -o "$t/b$n.o"
  link "$tests/article-$n.elf" "$t/b$n.o" 0
done

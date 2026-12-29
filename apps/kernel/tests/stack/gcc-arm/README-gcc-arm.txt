Real ARM compiler output for Kernel's stack budget (tests/stack_gcc_arm.rs). The source is ../gcc/tasks.c and ../gcc/lib.c.

Compiler: arm-none-eabi-gcc (15:14.2.rel1-1) 14.2.1 20241119, on the test computer (Linux). Target: Cortex-M4, Thumb, no FPU.
Command, run in this folder (tools/check/kernel-stack-arm-gen.sh does it):
  arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -Os -fno-optimize-sibling-calls -c -fcallgraph-info=su -fstack-usage tasks.c -o tasks.o
  arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -Os -fno-optimize-sibling-calls -c -fcallgraph-info=su -fstack-usage lib.c   -o lib.o
-fno-optimize-sibling-calls keeps GCC from turning fact's recursion into a loop. Nothing was linked and nothing ran on a chip:
these are compile-only call graphs. With -Os GCC cloned some functions (d2.constprop, fmt.constprop) and removed the
variable-length array of dyn_task (its frame reads "0 bytes (static)"), so the "dynamic" case is covered by the x86 files only.

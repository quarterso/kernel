Real compiler output for Kernel's stack budget (tests/stack_gcc.rs).

Compiler: gcc (Ubuntu 15.2.0-16ubuntu1) 15.2.0, the test computer's host GCC, in Linux. The target is x86-64. It is NOT an ARM target:
arm-none-eabi-gcc was not on the test computer. The .ci syntax is the same GCC front end, but ARM frame sizes and ARM call
instructions have not been seen.

Command, run in this folder (tools/check/kernel-stack-gcc-gen.sh does it):
  gcc -c -O0 -fno-stack-protector -fcallgraph-info=su -fstack-usage tasks.c -o tasks.o
  gcc -c -O0 -fno-stack-protector -fcallgraph-info=su -fstack-usage lib.c   -o lib.o
../gcc-protector holds the same two files built WITHOUT -fno-stack-protector (Ubuntu's default adds a call to
__stack_chk_fail in each function and makes frames larger).
The .su and .ci files are kept as the compiler wrote them.

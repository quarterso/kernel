/* Test data for Kernel's stack budget: the second file, with its own static "conv". x86-64 host GCC, NOT an ARM target. */
#define NI __attribute__((noinline))
volatile int lsink;
NI static int conv(int v) { volatile char t[56]; t[0] = (char)v; return t[0]; }
NI int lib_work(int v) { volatile char t[40]; t[0] = (char)conv(v); return t[0]; }

/* Test data for Kernel's stack budget. Compiled by the laptop's host GCC, so x86-64 and NOT an ARM target.
   See README-gcc.txt in this folder for the version and the exact command. */
#define NI __attribute__((noinline))

volatile int sink;
char buf[64];

/* task "uart": a chain of three */
NI static int conv(int v) { char t[40]; t[0] = (char)v; t[39] = 1; sink = t[0] + t[39]; return sink; }
NI static int fmt(int v) { char t[100]; t[0] = (char)conv(v); t[99] = 2; sink = t[0] + t[99]; return sink; }
NI void uart_task(void) { char t[24]; t[0] = (char)fmt(1); t[23] = 3; sink = t[0] + t[23]; }

/* task "sensor": a deep chain of six */
NI static int d6(int v) { volatile char t[16]; t[0] = (char)v; return t[0]; }
NI static int d5(int v) { volatile char t[32]; t[0] = (char)d6(v); return t[0]; }
NI static int d4(int v) { volatile char t[48]; t[0] = (char)d5(v); return t[0]; }
NI static int d3(int v) { volatile char t[64]; t[0] = (char)d4(v); return t[0]; }
NI static int d2(int v) { volatile char t[80]; t[0] = (char)d3(v); return t[0]; }
NI void sensor_task(void) { volatile char t[96]; t[0] = (char)d2(1); }

/* task "parser": recursion */
NI int fact(int n) { volatile char t[16]; t[0] = (char)n; return n <= 1 ? 1 : n * fact(n - 1); }
NI void parser_task(void) { sink = fact(5); }

/* task "dispatch": a call through a pointer */
static int (*volatile handler)(int) = conv;
NI void dispatch_task(void) { volatile char t[16]; t[0] = 1; sink = handler(t[0]); }

/* task "logger": a call to a function that is in no file we have (a vendor library): no figure */
extern int vendor_blob(int);
NI void logger_task(void) { volatile char t[32]; t[0] = 1; sink = vendor_blob(t[0]); }

/* task "cross": a call into another file, where a static function has the same name as one here */
extern int lib_work(int);
NI void cross_task(void) { volatile char t[8]; t[0] = 1; sink = lib_work(t[0]); }

/* task "dyn": a frame whose size is known only when it runs */
NI void dyn_task(int n) { char t[n]; t[0] = 1; sink = t[0]; }

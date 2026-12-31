/* Firmware for QEMU's mps2-an386 board (Cortex-M4). It prints a temperature over UART0 and through RTT, and after a few
   readings it runs into a hard fault on purpose, printing the fault registers as real firmware should. */
#include <stdint.h>

#define UART0_DATA (*(volatile uint32_t *)0x40004000u)
#define UART0_STATE (*(volatile uint32_t *)0x40004004u)
#define UART0_CTRL (*(volatile uint32_t *)0x40004008u)
#define UART0_BAUDDIV (*(volatile uint32_t *)0x40004010u)
#define CFSR (*(volatile uint32_t *)0xE000ED28u)
#define HFSR (*(volatile uint32_t *)0xE000ED2Cu)

/* The RTT control block, laid out as SEGGER describes it, with one channel up. */
struct channel {
    const char *name;
    char *buffer;
    uint32_t size;
    volatile uint32_t write, read;
    uint32_t flags;
};
struct {
    char id[16];
    int up, down;
    struct channel first;
} _SEGGER_RTT;
static char rtt_buffer[512];

static void rtt_start(void)
{
    static const char id[] = "SEGGER RTT";
    _SEGGER_RTT.up = 1;
    _SEGGER_RTT.first.name = "Terminal";
    _SEGGER_RTT.first.buffer = rtt_buffer;
    _SEGGER_RTT.first.size = sizeof rtt_buffer;
    for (unsigned i = 0; i < sizeof id; i++)
        _SEGGER_RTT.id[i] = id[i];
}

/* A character that has no room is dropped, so the program never waits for a reader. */
static void rtt_put(char c)
{
    uint32_t at = _SEGGER_RTT.first.write, next = (at + 1) % sizeof rtt_buffer;
    if (next == _SEGGER_RTT.first.read)
        return;
    rtt_buffer[at] = c;
    _SEGGER_RTT.first.write = next;
}

static void put(char c)
{
    while (UART0_STATE & 1u) {
    }
    UART0_DATA = (uint8_t)c;
    rtt_put(c);
}

static void say(const char *s)
{
    while (*s)
        put(*s++);
}

static void number(uint32_t v)
{
    char digits[10];
    int n = 0;
    do {
        digits[n++] = (char)('0' + v % 10);
        v /= 10;
    } while (v);
    while (n)
        put(digits[--n]);
}

static void hex(uint32_t v)
{
    say("0x");
    for (int i = 28; i >= 0; i -= 4)
        put("0123456789abcdef"[(v >> i) & 15]);
}

__attribute__((noinline)) static uint32_t read_sensor(uint32_t tick)
{
    if (tick == 8)
        __asm volatile("udf #0"); /* the fault to find */
    return 20 + tick;
}

__attribute__((used)) void report(const uint32_t *frame)
{
    say("HardFault\r\n  CFSR  = ");
    hex(CFSR);
    say("   HFSR = ");
    hex(HFSR);
    say("\r\nStacked registers\r\n  r0  = ");
    hex(frame[0]);
    say("   r1   = ");
    hex(frame[1]);
    say("\r\n  r2  = ");
    hex(frame[2]);
    say("   r3   = ");
    hex(frame[3]);
    say("\r\n  r12 = ");
    hex(frame[4]);
    say("   xpsr = ");
    hex(frame[7]);
    say("\r\n  lr  = ");
    hex(frame[5]);
    say("   pc   = ");
    hex(frame[6]);
    say("\r\n");
    for (;;) {
    }
}

__attribute__((naked)) void HardFault_Handler(void)
{
    __asm volatile("mov r0, sp\n"
                   "b report");
}

void Reset_Handler(void)
{
    UART0_BAUDDIV = 16;
    UART0_CTRL = 1; /* transmit on */
    rtt_start();
    say("boot\r\n");
    for (uint32_t tick = 0;; tick++) {
        uint32_t t = read_sensor(tick);
        say("temp=");
        number(t);
        say("\r\n");
        for (volatile uint32_t wait = 0; wait < 20000000; wait++) {
        }
    }
}

__attribute__((section(".isr_vector"), used)) void (*const vectors[16])(void) = {
    (void (*)(void))0x20010000, Reset_Handler, HardFault_Handler, HardFault_Handler,
};

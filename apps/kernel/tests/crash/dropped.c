/* Flash that begins at 0, and a function in another file (gone.c) that the linker threw out. Its debug information stays
   and says address 0, and it is long enough to reach over these. */
#include <stdint.h>

extern volatile uint32_t out[4];
volatile uint32_t out[4];

__attribute__((noinline)) uint32_t here(uint32_t *p)
{
    return *p + 1;
}

__attribute__((noinline)) void caller(void)
{
    out[2] = here((uint32_t *)0x0badcafe);
}

void Reset_Handler(void)
{
    for (;;) {
        caller();
        caller();
    }
}

__attribute__((section(".vectors"), used)) void (*const VECTORS[16])(void) = {(void (*)(void))0x20001000, Reset_Handler};

/* The same code under a second name, as linkers fold functions that are alike. */
void zz_caller(void) __attribute__((alias("caller")));

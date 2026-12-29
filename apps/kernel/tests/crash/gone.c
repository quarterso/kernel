/* Functions that the linker throws out, see dropped.c. */
#include <stdint.h>

extern volatile uint32_t out[4];

__attribute__((section(".text.gone"), noinline)) void gone(uint32_t a)
{
    for (unsigned i = 0; i < 40; i++) {
        out[0] = a * 3 + i;
        out[1] = a * 5 + i;
        out[2] = a * 7 + i;
        out[3] = a * 11 + i;
        out[0] ^= out[1] + a;
        out[1] ^= out[2] + a;
        out[2] ^= out[3] + a;
        out[3] ^= out[0] + a;
    }
}

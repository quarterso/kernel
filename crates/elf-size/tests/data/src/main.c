#include "board.h"
// The boot table, two counters of which one begins at a number, and one shared word without an owner (COMMON).
extern u32 stack_top;
void start(void);
__attribute__((section(".boot"), used)) void *const boot[2] = {&stack_top, (void *)start};
u32 shared_word;
u32 interval = 250;
static u32 count;
__attribute__((section(".fast"), noinline)) u32 spin(u32 n) {
    volatile u32 i = 0;
    while (i < n) i = i + 1;
    return i;
}
__attribute__((noinline)) void a_function_with_a_name_that_is_so_long_that_the_linker_breaks_the_line(void) { count += 1; }
void start(void) {
    for (;;) {
        u8 frame[VERSION == 1 ? 24 : 56];
        for (u32 i = 0; i < sizeof frame; i++) frame[i] = (u8)(sensor_value() + i + count);
        sensor_step();
        a_function_with_a_name_that_is_so_long_that_the_linker_breaks_the_line();
        radio_send(frame, sizeof frame);
        shared_word = spin(interval);
    }
}

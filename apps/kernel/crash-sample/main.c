/* A thermometer with four sensors. crash.txt is an example for it, not from a real device: the code reads a fifth sensor. */
#include <stdint.h>

struct sensor {
    volatile uint32_t *data;
    uint32_t scale;
};

static const struct {
    struct sensor sensors[4];
    char unit[8];
} BOARD = {
    {
        {(volatile uint32_t *)0x40012440, 10},
        {(volatile uint32_t *)0x40012444, 10},
        {(volatile uint32_t *)0x40012448, 12},
        {(volatile uint32_t *)0x4001244c, 12},
    },
    "temp mC",
};

static volatile uint32_t shown[8];

static inline uint32_t read_sensor(const struct sensor *s)
{
    uint32_t raw = *s->data;
    return raw * s->scale;
}

/* Nobody looks whether there is a sensor with this number. */
__attribute__((noinline)) uint32_t temperature(unsigned which)
{
    const struct sensor *s = &BOARD.sensors[which];
    uint32_t first = read_sensor(s);

    return (first + read_sensor(s)) / 2;
}

__attribute__((noinline)) void show_all(unsigned count)
{
    for (unsigned i = 0; i < count; i++)
        shown[i] = temperature(i);
    shown[7] = (uint32_t)(uintptr_t)BOARD.unit;
}

__attribute__((noinline)) void Fault_Handler(void)
{
    for (;;) {
    }
}

__attribute__((noreturn)) void Reset_Handler(void)
{
    for (;;)
        show_all(5);
}

__attribute__((section(".vectors"), used)) void (*const VECTORS[16])(void) = {
    (void (*)(void))0x20005000, Reset_Handler, Fault_Handler, Fault_Handler, Fault_Handler, Fault_Handler, Fault_Handler,
};

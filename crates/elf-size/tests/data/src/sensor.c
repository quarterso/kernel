#include "board.h"
static u32 count; // main.c has one of the same name
static u32 readings[VERSION == 1 ? 16 : 64];
static const unsigned short curve[] = {0, 3, 11, 24, 42, 65, 93, 126, 164, 207, 255, 307, 364, 426, 493, 565};
void sensor_step(void) {
    readings[count % (sizeof readings / sizeof *readings)] = curve[count & 15];
    count++;
}
#if VERSION == 1
static u32 sensor_old(u32 x) { return curve[x & 15] * 3; }
u32 (*volatile sensor_hook)(u32) = sensor_old;
u32 sensor_value(void) { return sensor_hook(average(readings, sizeof readings / sizeof *readings)); }
#else
volatile u8 sensor_mode = 3;
u32 sensor_value(void) { return average(readings, sizeof readings / sizeof *readings) + sensor_mode; }
#endif

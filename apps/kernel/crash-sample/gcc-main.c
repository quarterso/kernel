/* A tiny Cortex-M4 program built by arm-none-eabi-gcc 14.2 (with a build ID), the real compiler's ELF for the serial monitor test. */
volatile int reading;
int read_sensor(int x) { return reading + x * 3; }
void Reset_Handler(void) { for (;;) reading = read_sensor(reading); }
__attribute__((section(".isr_vector"), used)) void (*const vectors[])(void) = { (void (*)(void))0x20001000, Reset_Handler };

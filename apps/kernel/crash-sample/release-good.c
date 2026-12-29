/* A release build of a small Cortex-M4 program, for the release gate: no debug information, no test key, no "DEBUG" text,
   and the watchdog is started and fed. The IWDG registers are the ones of STM32F4 (RM0090, "Independent watchdog"): the key
   register at 0x40003000 starts the watchdog with 0xCCCC and reloads it with 0xAAAA. */
#define IWDG_KR (*(volatile unsigned *)0x40003000)
volatile int reading;
void MX_IWDG_Init(void) { IWDG_KR = 0xCCCC; }
int read_sensor(int x) { return reading + x * 3; }
void Reset_Handler(void) { MX_IWDG_Init(); for (;;) { IWDG_KR = 0xAAAA; reading = read_sensor(reading); } }
__attribute__((section(".isr_vector"), used)) void (*const vectors[])(void) = { (void (*)(void))0x20001000, Reset_Handler };

/* The same program as a debug build, for the release gate: built with -g, it says DEBUG BUILD, it keeps a key that is only
   for tests, and it never starts a watchdog. */
volatile int reading;
const char *volatile banner = "DEBUG BUILD";
const unsigned char aes_test_key[16] = { 0x2b, 0x7e, 0x15, 0x16, 0x28, 0xae, 0xd2, 0xa6, 0xab, 0xf7, 0x15, 0x88, 0x09, 0xcf, 0x4f, 0x3c };
int read_sensor(int x) { int n = reading + x * 3 + aes_test_key[reading & 15];
  for (const char *p = banner; *p; p++) n += *p;
  return n; }
void Reset_Handler(void) { for (;;) reading = read_sensor(reading); }
__attribute__((section(".isr_vector"), used)) void (*const vectors[])(void) = { (void (*)(void))0x20001000, Reset_Handler };

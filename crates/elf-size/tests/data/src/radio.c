#include "board.h"
static const char name[] = "Quarter test radio";
u8 outgoing[128];
void radio_send(const u8 *p, u32 n) {
    for (u32 i = 0; i < n && i < sizeof outgoing; i++) outgoing[i] = p[i] ^ (u8)name[i % (sizeof name - 1)];
    outgoing[127] = (u8)checksum(outgoing, 127);
}

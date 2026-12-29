#include "board.h"
u32 checksum(const u8 *p, u32 n) {
    u32 s = 1;
    for (u32 i = 0; i < n; i++) s = (s << 5) + (s >> 27) + p[i];
    return s;
}
u32 never_called(u32 x) { return x * 7; }

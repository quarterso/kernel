#include "board.h"
u32 average(const u32 *p, u32 n) {
    volatile u32 copy[n]; // a stack that grows with n
    u32 s = 0;
    for (u32 i = 0; i < n; i++) copy[i] = p[i];
    for (u32 i = 0; i < n; i++) s += copy[i];
    return s >> 4;
}

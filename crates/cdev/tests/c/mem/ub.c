#include <stdio.h>
#include <limits.h>

int main(void) {
    volatile int big = INT_MAX;
    volatile int shift = 40;
    int a = big + 1;
    int b = 1 << shift;
    printf("%d %d\n", a, b);
    return 0;
}

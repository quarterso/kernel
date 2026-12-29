#include <stdio.h>

int main(void) {
    volatile unsigned turns = 0;
    puts("up");
    fflush(stdout);
    for (;;) {
        turns++;
    }
}

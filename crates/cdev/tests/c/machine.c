#include <stdio.h>

static int twice(int x) {
    int y = x * 2;
    return y;
}

int main(int argc, char **argv) {
    (void)argv;
    int a = argc + 4;
    int b = a * 3 + 1; /* straight line */
    int c = twice(b); /* a call */
    printf("%d\n", c); /* another call */
    return 0;
}

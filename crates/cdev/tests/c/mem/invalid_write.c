#include <stdio.h>
#include <stdlib.h>

int main(void) {
    char *s = malloc(5);
    volatile int n = 5;
    s[n] = '!';
    free(s);
    return 0;
}

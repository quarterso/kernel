#include <stdio.h>
#include <stdlib.h>

int main(void) {
    int *p = malloc(2 * sizeof(int));
    if (p[1] > 3) {
        puts("big");
    }
    free(p);
    return 0;
}

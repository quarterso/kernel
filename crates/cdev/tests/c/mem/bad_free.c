#include <stdio.h>
#include <stdlib.h>

int main(void) {
    int *p = malloc(4 * sizeof(int));
    int *q = p + 1;
    free(q);
    free(p);
    return 0;
}

#include <stdio.h>
#include <stdlib.h>

int main(void) {
    char name[32];
    int *a = malloc(3 * sizeof(int));
    a[0] = 1;
    if (fgets(name, sizeof name, stdin)) {
        printf("hello %s", name);
    }
    free(a);
    return 0;
}

#include <stdio.h>
#include <stdlib.h>

static int *make(int n) {
    int *a = malloc(n * sizeof(int));
    a[0] = n;
    return a;
}

int main(void) {
    int *a = make(10);
    printf("%d\n", a[0]);
    a = NULL;
    return 0;
}

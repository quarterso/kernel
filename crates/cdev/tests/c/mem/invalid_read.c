#include <stdio.h>
#include <stdlib.h>

int main(void) {
    int *a = calloc(5, sizeof(int));
    int sum = 0;
    for (int i = 0; i <= 5; i++) {
        sum += a[i];
    }
    printf("%d\n", sum);
    free(a);
    return 0;
}

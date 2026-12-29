#include <stdio.h>
#include <stdlib.h>

int main(void) {
    FILE *f = fopen("/etc/passwd", "r");
    int c = fgetc(f);
    printf("%d\n", c > 0);
    return 0;
}

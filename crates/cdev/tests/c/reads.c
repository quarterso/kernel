#include <stdio.h>

int main(void) {
    int c = getchar();
    if (c == EOF) {
        puts("end of input");
    } else {
        printf("read %c\n", c);
    }
    return 0;
}

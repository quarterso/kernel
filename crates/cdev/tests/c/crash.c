#include <stdio.h>
#include <string.h>

int main(void) {
    char *volatile nothing = NULL;
    printf("%zu\n", strlen(nothing));
    return 0;
}

#include <stdio.h>
#include <stdlib.h>

struct node {
    int value;
    struct node *next;
};

int main(void) {
    struct node *volatile head = NULL;
    printf("%d\n", head->value);
    return 0;
}

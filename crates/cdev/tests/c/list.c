#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct Node {
    int value;
    struct Node *next;
} Node;

struct point {
    int x, y;
};

int total = 7;

static Node *push(Node *head, int value) {
    Node *n = malloc(sizeof(Node));
    n->value = value;
    n->next = head;
    return n;
}

static int *wrong(void) {
    int local = 5;
    int *p = &local;
    return p;
}

int main(int argc, char **argv) {
    Node *head = NULL;
    Node *none = NULL;
    int nums[4] = {1, 2, 3, 4};
    struct point pos = {3, 4};
    int *mid = &nums[2];
    const char *word = "hello";
    int *gone = malloc(40);
    int *far = (int *)8;
    int *late = wrong();
    int *many = malloc(10 * sizeof(int));
    char **names = malloc(2 * sizeof(char *));
    int *global = &total;
    int sum = 0;
    for (int i = 0; i < 10; i++) {
        many[i] = i * i;
        sum += many[i];
    }
    for (int i = 0; i < 3; i++) {
        head = push(head, i);
    }
    names[0] = strdup("ada");
    names[1] = strdup("alan");
    free(gone);
    char line[32] = "";
    if (fgets(line, sizeof line, stdin) != NULL) {
        printf("got %s", line); // stop here
    }
    sum += pos.x;
    sum += *mid;
    printf("%s %d %d %d %s\n", word, sum, head->value, *global, argc > 1 ? argv[1] : "-");
    printf("%p %p %p %p\n", (void *)none, (void *)far, (void *)late, (void *)names);
    const char *mark = getenv("CDEV_MARK");
    printf("[%s] [%s]\n", mark ? mark : "", getenv("PATH") ? "yes" : "no");
    return 3;
}

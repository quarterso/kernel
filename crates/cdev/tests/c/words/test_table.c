/* The tests of the table, one line for each. */
#include "table.h"

#include <stdio.h>

static int wrong, number;

static void check(const char *what, unsigned want, unsigned got, int line) {
    number++;
    printf("%s %d - %s\n", want == got ? "ok" : "not ok", number, what);
    if (want != got) {
        printf("# test_table.c:%d: wanted %u, got %u\n", line, want, got);
        wrong++;
    }
}

int main(void) {
    Table *t = table_new(4);
    table_add(t, "tree");
    table_add(t, "tree");
    table_add(t, "leaf");
    check("a word seen twice", 2, table_get(t, "tree"), __LINE__);
    check("a word seen once", 1, table_get(t, "leaf"), __LINE__);
    check("a word never seen", 1, table_get(t, "root"), __LINE__); /* mistake: it is 0 */
    table_free(t);
    return wrong != 0;
}

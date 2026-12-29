#include "table.h"

#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>

#define BUCKETS  1021
#define MAX_WORD 64

// Reads text from standard input and prints how often each word is in it.
int main(void) {
    Table *t = table_create(BUCKETS);
    if (!t) {
        fprintf(stderr, "words: out of memory\n");
        return EXIT_FAILURE;
    }

    char word[MAX_WORD + 1];
    size_t length = 0;
    int c;
    do {
        c = getchar();
        if (c != EOF && isalpha(c)) {
            if (length < MAX_WORD) {
                word[length++] = (char) tolower(c);
            }
        } else if (length > 0) {
            word[length] = '\0';
            length = 0;
            if (!table_add(t, word)) {
                fprintf(stderr, "words: out of memory\n");
                table_delete(&t);
                return EXIT_FAILURE;
            }
        }
    } while (c != EOF);

    table_print(t);
    table_delete(&t);
    return EXIT_SUCCESS;
}

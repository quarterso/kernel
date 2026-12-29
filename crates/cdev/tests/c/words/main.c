/* Counts the words that it reads. "-d word" leaves a word out, "-s" says the longest one in capitals. */
#include "table.h"

#include <ctype.h>
#include <stdio.h>
#include <string.h>

static void shout(const char *word) {
    char big[8];
    size_t i;
    for (i = 0; word[i]; i++)
        big[i] = (char)toupper((unsigned char)word[i]); /* mistake: a word of 8 letters does not fit */
    big[i] = '\0';
    printf("longest: %s\n", big);
}

int main(int argc, char **argv) {
    Table *t = table_new(4);
    char word[64], longest[64] = "";
    int unused; /* mistake: gcc warns about it */
    while (scanf("%63s", word) == 1) {
        table_add(t, word);
        if (strlen(word) > strlen(longest))
            strcpy(longest, word);
    }
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "-d") == 0 && i + 1 < argc)
            table_drop(t, argv[++i]);
        else if (strcmp(argv[i], "-s") == 0)
            shout(longest);
    }
    table_print(t);
    table_free(t);
    return 0;
}

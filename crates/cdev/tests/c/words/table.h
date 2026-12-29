#ifndef TABLE_H
#define TABLE_H
#include <stddef.h>

/* One word and how often it was seen. Words that land in the same place hang on one chain. */
typedef struct Node {
    char *word;
    unsigned count;
    struct Node *next;
} Node;

typedef struct Table {
    size_t size;
    size_t used;
    Node **slots;
    unsigned lengths[8]; /* how many words have 1, 2, 3 ... letters */
} Table;

Table *table_new(size_t size);
void table_add(Table *t, const char *word);
unsigned table_get(const Table *t, const char *word);
int table_drop(Table *t, const char *word);
void table_print(const Table *t);
void table_free(Table *t);

#endif

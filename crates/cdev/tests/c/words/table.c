/* A hash table with chains. Made for the tests of Kernel, with mistakes on purpose: see README. */
#include "table.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static size_t place(const Table *t, const char *word) {
    size_t h = 5381;
    for (const char *c = word; *c; c++)
        h = h * 33 + (unsigned char)*c;
    return h % t->size;
}

Table *table_new(size_t size) {
    Table *t = calloc(1, sizeof(Table));
    t->size = size;
    t->slots = calloc(size, sizeof(Node *));
    return t;
}

void table_add(Table *t, const char *word) {
    size_t at = place(t, word);
    size_t letters = strlen(word);
    t->lengths[(letters - 1) % 8]++;
    for (Node *n = t->slots[at]; n; n = n->next) {
        if (strcmp(n->word, word) == 0) {
            n->count++;
            return;
        }
    }
    Node *n = malloc(sizeof(Node));
    n->word = malloc(letters + 1);
    strcpy(n->word, word);
    n->count = 1;
    n->next = t->slots[at];
    t->slots[at] = n;
    t->used++;
}

unsigned table_get(const Table *t, const char *word) {
    for (Node *n = t->slots[place(t, word)]; n; n = n->next)
        if (strcmp(n->word, word) == 0)
            return n->count;
    return 0;
}

int table_drop(Table *t, const char *word) {
    for (Node **at = &t->slots[place(t, word)]; *at; at = &(*at)->next) {
        Node *n = *at;
        if (strcmp(n->word, word) == 0) {
            free(n->word);
            free(n);
            *at = n->next; /* mistake: n is gone already */
            t->used--;
            return 1;
        }
    }
    return 0;
}

void table_print(const Table *t) {
    for (size_t i = 0; i < t->size; i++)
        for (Node *n = t->slots[i]; n; n = n->next)
            printf("%s %u\n", n->word, n->count);
}

void table_free(Table *t) {
    for (size_t i = 0; i < t->size; i++) {
        Node *n = t->slots[i];
        while (n) {
            Node *next = n->next;
            free(n); /* mistake: the word of n is never given back */
            n = next;
        }
    }
    free(t->slots);
    free(t);
}

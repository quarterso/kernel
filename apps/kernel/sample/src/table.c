#include "table.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct Node {
    char *word;
    unsigned count;
    struct Node *next;
} Node;

struct Table {
    Node **buckets;
    size_t length;
    size_t size;
};

static size_t hash(const char *s) {
    size_t h = 5381;
    while (*s) {
        h = h * 33 + (unsigned char) *s++;
    }
    return h;
}

Table *table_create(size_t buckets) {
    Table *t = malloc(sizeof(Table));
    if (t) {
        t->length = buckets;
        t->size = 0;
        t->buckets = calloc(buckets, sizeof(Node *));
        if (!t->buckets) {
            free(t);
            t = NULL;
        }
    }
    return t;
}

void table_delete(Table **t) {
    if (!t || !*t) {
        return;
    }
    for (size_t i = 0; i < (*t)->length; i++) {
        Node *n = (*t)->buckets[i];
        while (n) {
            Node *next = n->next;
            free(n->word);
            free(n);
            n = next;
        }
    }
    free((*t)->buckets);
    free(*t);
    *t = NULL;
}

static Node *find(const Table *t, const char *word) {
    Node *n = t->buckets[hash(word) % t->length];
    while (n && strcmp(n->word, word) != 0) {
        n = n->next;
    }
    return n;
}

bool table_add(Table *t, const char *word) {
    Node *n = find(t, word);
    if (n) {
        n->count++;
        return true;
    }
    n = malloc(sizeof(Node));
    if (!n) {
        return false;
    }
    n->word = malloc(strlen(word) + 1);
    if (!n->word) {
        free(n);
        return false;
    }
    strcpy(n->word, word);
    n->count = 1;
    size_t b = hash(word) % t->length;
    n->next = t->buckets[b];
    t->buckets[b] = n;
    t->size++;
    return true;
}

unsigned table_count(const Table *t, const char *word) {
    const Node *n = find(t, word);
    return n ? n->count : 0;
}

size_t table_size(const Table *t) {
    return t->size;
}

void table_print(const Table *t) {
    for (size_t i = 0; i < t->length; i++) {
        for (const Node *n = t->buckets[i]; n; n = n->next) {
            printf("%u %s\n", n->count, n->word);
        }
    }
}

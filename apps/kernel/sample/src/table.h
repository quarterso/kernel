#pragma once

#include <stdbool.h>
#include <stddef.h>

// A hash table from words to counts. Each bucket is a linked list.
typedef struct Table Table;

Table *table_create(size_t buckets);
void table_delete(Table **t);

// Adds one to the count of a word. Returns false when memory runs out.
bool table_add(Table *t, const char *word);
unsigned table_count(const Table *t, const char *word);
size_t table_size(const Table *t);
void table_print(const Table *t);
